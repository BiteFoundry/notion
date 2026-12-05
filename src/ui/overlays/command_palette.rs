//! Notion Quick Find & Command Palette (`Ctrl+K` / `Ctrl+P`):
//! Fuzzy SQLite FTS5 search across pages & databases combined with instant workspace commands.

use std::cell::Ref;

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use crate::ui::{
    action::{Action, NotionActionId, NOTION_ACTIONS},
    app::{AppState, UiState},
    hitmap::{HitMap, HitTarget},
    overlays::{centered_rect, draw_modal_card, scroll_selection_clamped, OverlayOutcome},
};

#[derive(Debug, Clone)]
struct PaletteEntry {
    badge: String,
    label: String,
    detail: String,
    action: Action,
}

#[derive(Debug, Clone, Default)]
pub struct CommandPalette {
    pub query: String,
    pub selected: usize,
    cache: super::QueryCache<PaletteEntry>,
}

impl CommandPalette {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn select(&mut self, index: usize) {
        self.selected = index;
    }

    fn entries(&self, app: &AppState) -> Vec<PaletteEntry> {
        let q = self.query.trim();
        let lower = q.to_ascii_lowercase();
        let mut out = Vec::new();

        // 1. Live FTS5 / LIKE search when query is non-empty, else top recent pages/DBs
        if !q.is_empty() {
            if let Ok(hits) = app.storage.search_local(&app.workspace_id, q, 12) {
                for h in hits {
                    let is_db = h.item_type == "database";
                    let icon =
                        h.icon
                            .unwrap_or_else(|| if is_db { "🗂".into() } else { "📄".into() });
                    out.push(PaletteEntry {
                        badge: if is_db { "DB".into() } else { "PAGE".into() },
                        label: format!("{icon} {}", h.title),
                        detail: h.snippet,
                        action: if is_db {
                            Action::OpenDatabaseById(h.id)
                        } else {
                            Action::OpenPageById(h.id)
                        },
                    });
                }
            }
        } else {
            for p in app.pages.iter().filter(|p| !p.archived).take(6) {
                out.push(PaletteEntry {
                    badge: "PAGE".into(),
                    label: format!("{} {}", p.display_icon(), p.display_title()),
                    detail: p.properties_summary.clone(),
                    action: Action::OpenPageById(p.id.clone()),
                });
            }
            for d in app.databases.iter().take(4) {
                out.push(PaletteEntry {
                    badge: "DB".into(),
                    label: format!("{} {}", d.display_icon(), d.display_title()),
                    detail: d.description.clone(),
                    action: Action::OpenDatabaseById(d.id.clone()),
                });
            }
        }

        // 2. Workspace commands derived from the single-source-of-truth ActionRegistry
        for desc in NOTION_ACTIONS.all() {
            if matches!(desc.id, NotionActionId::OpenCommandPalette) {
                continue;
            }
            let sc = desc.keys.join(" ");
            if lower.is_empty()
                || desc.label.to_ascii_lowercase().contains(&lower)
                || desc.group.to_ascii_lowercase().contains(&lower)
                || sc.to_ascii_lowercase().contains(&lower)
                || desc.keys.concat().to_ascii_lowercase().contains(&lower)
            {
                out.push(PaletteEntry {
                    badge: "CMD".into(),
                    label: desc.label.to_string(),
                    detail: sc,
                    action: desc.id.to_action(),
                });
            }
        }

        out
    }

    fn cached_entries(&self, app: &AppState) -> Ref<'_, [PaletteEntry]> {
        super::cached_query_rows(&self.cache, &self.query, app, || self.entries(app))
    }

    pub fn handle(&mut self, action: &Action, app: &AppState, _ui: &UiState) -> OverlayOutcome {
        // Query edits only change `query`; the next draw builds the new list.
        let len = match action {
            Action::CloseOverlay | Action::Input(_) | Action::Backspace | Action::Paste(_) => 0,
            _ => self.cached_entries(app).len(),
        };
        match action {
            Action::CloseOverlay => OverlayOutcome::Close,
            Action::Quit | Action::QuitConfirm => OverlayOutcome::NotHandled,
            Action::MoveUp => {
                if len > 0 {
                    let cur = self.selected.min(len - 1);
                    self.selected = (cur + len - 1) % len;
                }
                OverlayOutcome::Handled
            }
            Action::MoveDown => {
                if len > 0 {
                    let cur = self.selected.min(len - 1);
                    self.selected = (cur + 1) % len;
                }
                OverlayOutcome::Handled
            }
            Action::PageUp => {
                self.selected = scroll_selection_clamped(self.selected, len, -5);
                OverlayOutcome::Handled
            }
            Action::PageDown => {
                self.selected = scroll_selection_clamped(self.selected, len, 5);
                OverlayOutcome::Handled
            }
            Action::CursorHome | Action::ScrollTop => {
                self.selected = 0;
                OverlayOutcome::Handled
            }
            Action::CursorEnd | Action::ScrollBottom => {
                self.selected = len.saturating_sub(1);
                OverlayOutcome::Handled
            }
            Action::MouseScroll { delta, .. } => {
                self.selected = scroll_selection_clamped(self.selected, len, *delta as isize);
                OverlayOutcome::Handled
            }
            Action::Backspace => {
                self.query.pop();
                self.selected = 0;
                OverlayOutcome::Handled
            }
            Action::Input(ch) => {
                self.query.push(*ch);
                self.selected = 0;
                OverlayOutcome::Handled
            }
            Action::Paste(text) => {
                self.query.push_str(&text.replace(['\r', '\n'], " "));
                self.selected = 0;
                OverlayOutcome::Handled
            }
            Action::Activate | Action::OverlaySubmit => {
                let idx = self.selected.min(len.saturating_sub(1));
                if let Some(entry) = self.cached_entries(app).get(idx) {
                    OverlayOutcome::CloseAndDispatch(entry.action.clone())
                } else {
                    OverlayOutcome::Close
                }
            }
            _ => OverlayOutcome::Handled,
        }
    }

    pub fn draw(
        &self,
        frame: &mut Frame,
        area: Rect,
        app: &AppState,
        ui: &UiState,
        hitmap: &mut HitMap,
    ) {
        let theme = &ui.theme;
        let rect = centered_rect(area, area.width.saturating_sub(8).min(82), 20);
        bitefoundry_tui_chrome::clear_box_area(frame.buffer_mut(), rect);
        hitmap.add(rect, HitTarget::OverlayBody);

        let inner = draw_modal_card(
            frame,
            rect,
            "Quick Find & Commands (Ctrl+K) · Enter Open · Esc Close",
            ui,
        );
        if inner.width < 10 || inner.height < 3 {
            return;
        }

        let search_glyph = if ui.icons.is_ascii() {
            format!(" {} ", ui.icons.search)
        } else {
            " 🔍 ".to_string()
        };
        let cursor_glyph = if ui.icons.is_ascii() { "|" } else { "▏" };
        let input_line = Line::from(vec![
            Span::styled(search_glyph, theme.accent_style()),
            Span::raw(self.query.clone()),
            Span::styled(cursor_glyph, theme.accent_style()),
        ]);
        frame.render_widget(
            Paragraph::new(input_line),
            Rect::new(inner.x, inner.y, inner.width, 1),
        );

        let items = self.cached_entries(app);
        let list_h = inner.height.saturating_sub(2) as usize;
        let active_sel = self.selected.min(items.len().saturating_sub(1));
        let offset = crate::ui::chrome::selection_offset(active_sel, list_h, items.len());

        for (row, entry) in items.iter().skip(offset).take(list_h).enumerate() {
            let idx = offset + row;
            let y = inner.y + 2 + row as u16;
            let is_sel = idx == active_sel;
            let style = if is_sel {
                theme.selection()
            } else {
                Style::default().bg(theme.bg_elevated).fg(theme.fg_primary)
            };
            let badge_style = if entry.badge == "DB" {
                Style::default()
                    .fg(theme.accent_soft)
                    .add_modifier(Modifier::BOLD)
            } else if entry.badge == "PAGE" {
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD)
            } else {
                theme.muted_style()
            };
            let left_budget = (inner.width as usize).saturating_sub(22).max(10);
            let line = Line::from(vec![
                Span::styled(format!(" [{:<4}] ", entry.badge), badge_style),
                Span::styled(
                    crate::ui::chrome::truncate_width(&entry.label, left_budget),
                    style,
                ),
                Span::styled("  ", style),
                Span::styled(
                    crate::ui::chrome::truncate_width(&entry.detail, 14),
                    theme.muted_style(),
                ),
            ]);
            frame.render_widget(
                Paragraph::new(line).style(style),
                Rect::new(inner.x, y, inner.width, 1),
            );
            hitmap.add_line(
                inner.x,
                y,
                inner.width,
                HitTarget::OverlayItem { index: idx },
            );
        }
    }
}
