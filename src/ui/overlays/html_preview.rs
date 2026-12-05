//! Interactive HTML Viewer Overlay (`Overlay::HtmlPreview`) backed by `bitefoundry-html`
//! and `bitefoundry-tui-preview`.
//!
//! - `0 MB` idle on static HTML; on-demand QuickJS-NG sandbox when `<script>` / `on*` handlers exist,
//!   dropped immediately when the overlay closes.
//! - Keyboard focus cycling (`Tab` / `Shift+Tab`), activation (`Enter` / `Space`), inline `<input>`
//!   editing, mouse `click_at`, Rendered ↔ Raw toggle (`m`), and lazy localhost Axum serving (`o`).

mod graphics;

#[cfg(test)]
#[path = "html_preview_tests.rs"]
mod tests;

use std::collections::HashMap;
use std::fmt;

use bitefoundry_html::{HtmlEffect, HtmlTheme, HtmlViewSession, SourceKind};
use bitefoundry_tui_mouse::{render_scrollbar, ScrollbarGeom, ScrollbarStyle};
use bitefoundry_tui_preview::{
    html_theme_from_tokens, mask_pixel_cells, CachedHtmlGraphic, HtmlPreviewState,
};
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
    Frame,
};
use unicode_width::UnicodeWidthStr;

use crate::{
    img_preview::{self, TerminalImageProtocol},
    ui::{
        action::Action,
        app::{AppState, UiState},
        hitmap::{ButtonId, HitMap, HitTarget},
        overlays::OverlayOutcome,
        theme::Theme,
    },
};

pub struct HtmlPreviewOverlay {
    pub title: String,
    pub session: HtmlViewSession,
    pub body_rect: Rect,
    pub last_max_scroll: u16,
    graphic_cache: HashMap<(usize, u16, TerminalImageProtocol), CachedHtmlGraphic>,
    cropped_payloads: graphics::CroppedPayloads,
}

impl Drop for HtmlPreviewOverlay {
    fn drop(&mut self) {
        self.graphic_cache.clear();
    }
}

impl fmt::Debug for HtmlPreviewOverlay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HtmlPreviewOverlay")
            .field("title", &self.title)
            .field("raw_mode", &self.session.raw_mode)
            .field("js_active", &self.session.js_active)
            .field("scroll_y", &self.session.scroll_y)
            .field("focused_control", &self.session.focused_control)
            .field("editing_input", &self.session.editing_input)
            .field("cached_graphics", &self.graphic_cache.len())
            .finish()
    }
}

impl HtmlPreviewOverlay {
    pub fn new(title: impl Into<String>, raw_html: String) -> Self {
        let title_str = title.into();
        let mut session = HtmlViewSession::new(
            (!title_str.trim().is_empty()).then_some(title_str.clone()),
            raw_html,
        );
        let resolved_title = session
            .title()
            .filter(|t| !t.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                if title_str.trim().is_empty() {
                    "HTML Preview".to_string()
                } else {
                    title_str
                }
            });
        for eff in session.take_pending_effects() {
            if let HtmlEffect::Toast(msg) = eff {
                session.last_status = Some(msg);
            }
        }
        Self {
            title: resolved_title,
            session,
            body_rect: Rect::default(),
            last_max_scroll: 0,
            graphic_cache: HashMap::new(),
            cropped_payloads: graphics::CroppedPayloads::default(),
        }
    }

    pub fn new_markdown(title: impl Into<String>, raw_md: String) -> Self {
        let title_str = title.into();
        let session = HtmlViewSession::new_markdown(
            (!title_str.trim().is_empty()).then_some(title_str.clone()),
            raw_md,
        );
        let resolved_title = session
            .title()
            .filter(|t| !t.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                if title_str.trim().is_empty() {
                    "Markdown Preview".to_string()
                } else {
                    title_str
                }
            });
        Self {
            title: resolved_title,
            session,
            body_rect: Rect::default(),
            last_max_scroll: 0,
            graphic_cache: HashMap::new(),
            cropped_payloads: graphics::CroppedPayloads::default(),
        }
    }

    pub fn accepts_text(&self) -> bool {
        self.session.editing_input.is_some()
    }

    pub fn toggle_raw_mode(&mut self) {
        if self.session.editing_input.is_some() {
            let _ = self.session.finish_editing();
        }
        let raw = self.session.toggle_raw_mode();
        self.session.scroll_y = 0;
        self.session.last_status = Some(match (self.session.source_kind(), raw) {
            (SourceKind::Markdown, true) => "Raw Markdown source view".to_string(),
            (SourceKind::Markdown, false) => "Rendered Markdown view".to_string(),
            (SourceKind::Html, true) => "Raw HTML source view".to_string(),
            (SourceKind::Html, false) => "Rendered interactive view".to_string(),
        });
    }

    pub fn modal_rect(area: Rect) -> Rect {
        HtmlPreviewState::modal_rect(area)
    }

    pub fn html_theme_from(theme: &Theme) -> HtmlTheme {
        html_theme_from_tokens(&theme.to_tokens())
    }

    pub fn handle(&mut self, action: &Action) -> OverlayOutcome {
        if self.session.editing_input.is_some() {
            return match action {
                Action::Quit | Action::QuitConfirm => OverlayOutcome::NotHandled,
                Action::CloseOverlay | Action::Activate | Action::OverlaySubmit => {
                    let effs = self.session.finish_editing();
                    self.apply_effects(effs)
                }
                Action::Tab => {
                    let _ = self.session.finish_editing();
                    self.session.focus_next_control();
                    OverlayOutcome::Handled
                }
                Action::PrevFocus => {
                    let _ = self.session.finish_editing();
                    self.session.focus_prev_control();
                    OverlayOutcome::Handled
                }
                Action::Backspace => {
                    self.session.backspace();
                    OverlayOutcome::Handled
                }
                Action::Input(ch) => {
                    self.session.input_char(*ch);
                    OverlayOutcome::Handled
                }
                Action::Paste(text) => {
                    for ch in text.chars() {
                        if ch != '\r' && ch != '\n' {
                            self.session.input_char(ch);
                        }
                    }
                    OverlayOutcome::Handled
                }
                _ => OverlayOutcome::Handled,
            };
        }

        match action {
            Action::CloseOverlay | Action::Input('q') => OverlayOutcome::Close,
            Action::Quit | Action::QuitConfirm => OverlayOutcome::NotHandled,
            Action::Tab => {
                self.session.focus_next_control();
                OverlayOutcome::Handled
            }
            Action::PrevFocus => {
                self.session.focus_prev_control();
                OverlayOutcome::Handled
            }
            Action::Activate | Action::OverlaySubmit | Action::Input(' ') => {
                let effs = self.session.activate_focused();
                self.apply_effects(effs)
            }
            Action::Input('m') | Action::Input('M') | Action::Input('r') | Action::Input('R') => {
                self.toggle_raw_mode();
                OverlayOutcome::Handled
            }
            Action::OpenActiveInBrowser | Action::Input('o') | Action::Input('O') => {
                OverlayOutcome::Dispatch(Action::ServeActiveHtml)
            }
            Action::MoveUp | Action::Input('k') => {
                self.session.scroll_y = self.session.scroll_y.saturating_sub(2);
                OverlayOutcome::Handled
            }
            Action::MoveDown | Action::Input('j') => {
                self.session.scroll_y = self.session.scroll_y.saturating_add(2);
                OverlayOutcome::Handled
            }
            Action::PageUp => {
                self.session.scroll_y = self.session.scroll_y.saturating_sub(10);
                OverlayOutcome::Handled
            }
            Action::PageDown => {
                self.session.scroll_y = self.session.scroll_y.saturating_add(10);
                OverlayOutcome::Handled
            }
            Action::CursorHome | Action::ScrollTop | Action::Input('g') => {
                self.session.scroll_y = 0;
                OverlayOutcome::Handled
            }
            Action::CursorEnd | Action::ScrollBottom | Action::Input('G') => {
                self.session.scroll_y = u16::MAX;
                OverlayOutcome::Handled
            }
            Action::MouseScroll { delta, .. } => {
                if *delta < 0 {
                    self.session.scroll_y = self.session.scroll_y.saturating_sub((-*delta) as u16);
                } else {
                    self.session.scroll_y = self.session.scroll_y.saturating_add(*delta as u16);
                }
                OverlayOutcome::Handled
            }
            _ => OverlayOutcome::Handled,
        }
    }

    /// Maps a terminal mouse click `(col, row)` inside the overlay body to `(line_index, rel_col)`
    /// and invokes `HtmlViewSession::click_at`.
    pub fn handle_click(&mut self, col: u16, row: u16) -> OverlayOutcome {
        if self.body_rect.width == 0 || self.body_rect.height == 0 {
            return OverlayOutcome::Handled;
        }
        if col >= self.body_rect.x
            && col < self.body_rect.right()
            && row >= self.body_rect.y
            && row < self.body_rect.bottom()
        {
            let line_index = self.session.scroll_y as usize + (row - self.body_rect.y) as usize;
            let rel_col = col - self.body_rect.x;
            let effs = self.session.click_at(line_index, rel_col);
            return self.apply_effects(effs);
        }
        OverlayOutcome::Handled
    }

    fn apply_effects(&mut self, effects: Vec<HtmlEffect>) -> OverlayOutcome {
        let mut open_url: Option<String> = None;
        let mut toast: Option<String> = None;

        for eff in effects {
            match eff {
                HtmlEffect::None | HtmlEffect::DomChanged => {}
                HtmlEffect::OpenUrl(url) => {
                    open_url = Some(url);
                }
                HtmlEffect::Toast(msg) => {
                    self.session.last_status = Some(msg.clone());
                    toast = Some(msg);
                }
                HtmlEffect::FormSubmitted { action, fields } => {
                    let pairs = fields
                        .iter()
                        .map(|(k, v)| format!("{k}={v}"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let msg = if action.trim().is_empty() {
                        format!("Form submitted ({pairs})")
                    } else {
                        format!("Form -> {action} ({pairs})")
                    };
                    self.session.last_status = Some(msg.clone());
                    toast = Some(msg);
                }
            }
        }

        if let Some(url) = open_url {
            return OverlayOutcome::Dispatch(Action::OpenUrl(url));
        }
        if let Some(msg) = toast {
            return OverlayOutcome::Dispatch(Action::ShowToast(msg));
        }
        OverlayOutcome::Handled
    }

    pub fn draw(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        _app: &AppState,
        ui: &mut UiState,
        hitmap: &mut HitMap,
    ) {
        let theme = ui.theme.clone();
        let rect = Self::modal_rect(area);
        bitefoundry_tui_chrome::clear_box_area(frame.buffer_mut(), rect);
        hitmap.add(rect, HitTarget::OverlayBody);

        let inner = self.draw_header(frame, rect, &theme, hitmap);
        if inner.width == 0 || inner.height == 0 {
            self.body_rect = Rect::default();
            return;
        }

        let body_h = inner.height.saturating_sub(1).max(1);
        let footer_y = inner.y + inner.height.saturating_sub(1);
        let html_theme = Self::html_theme_from(&theme);

        // Reserve 1 column for a potential scrollbar upfront so `HtmlViewSession`'s 1-slot
        // layout cache hits on every frame without 2-pass width thrashing.
        let content_w = if inner.width > 3 {
            inner.width.saturating_sub(1)
        } else {
            inner.width
        };

        let (total_rows, controls_len, graphics, sy, mut visible_lines) = {
            let cur_scroll = self.session.scroll_y;
            let rendered = self
                .session
                .render(content_w, &html_theme, ui.show_inline_hrefs);
            let total_rows = rendered.lines.len();
            let max_scroll = total_rows
                .saturating_sub(body_h as usize)
                .min(u16::MAX as usize) as u16;
            let sy = cur_scroll.min(max_scroll);
            let view_start = sy as usize;
            let view_end = view_start.saturating_add(body_h as usize).min(total_rows);
            (
                total_rows,
                rendered.controls.len(),
                rendered.graphics.clone(),
                sy,
                rendered.lines[view_start..view_end].to_vec(),
            )
        };
        let show_scrollbar = total_rows > body_h as usize && inner.width > 3;
        let max_scroll = total_rows
            .saturating_sub(body_h as usize)
            .min(u16::MAX as usize) as u16;
        self.last_max_scroll = max_scroll;
        self.session.scroll_y = sy;
        let view_start = sy as usize;
        let view_end = view_start.saturating_add(body_h as usize).min(total_rows);

        self.body_rect = Rect::new(inner.x, inner.y, content_w, body_h);
        let bg_rgb = img_preview::color_to_rgb(theme.bg_elevated, (24, 24, 30));
        let pixel_skip_rects = self.render_inline_graphics(
            &graphics,
            (view_start, view_end),
            bg_rgb,
            ui,
            &mut visible_lines,
        );

        frame.render_widget(
            Paragraph::new(visible_lines)
                .style(Style::default().bg(theme.bg_elevated).fg(theme.fg_primary)),
            self.body_rect,
        );

        for g_rect in pixel_skip_rects {
            mask_pixel_cells(frame.buffer_mut(), g_rect);
        }

        if show_scrollbar {
            let sb_area = Rect::new(inner.right().saturating_sub(1), inner.y, 1, body_h);
            let geom = ScrollbarGeom::new(sb_area, total_rows, body_h as usize, sy as usize);
            render_scrollbar(
                frame.buffer_mut(),
                geom,
                Style::default().fg(theme.accent),
                theme.muted_style(),
                ScrollbarStyle::TrackAndThumb,
            );
        }

        if inner.height >= 2 {
            self.draw_footer(frame, inner, footer_y, controls_len, &theme);
        }
    }

    fn draw_header(
        &self,
        frame: &mut Frame,
        rect: Rect,
        theme: &Theme,
        hitmap: &mut HitMap,
    ) -> Rect {
        let mode_pill = if self.session.raw_mode {
            "[m: Raw]"
        } else {
            "[m: Rendered]"
        };
        let serve_pill = "[o: Serve]";
        let close_pill = "[✕ Esc]";
        let pills_w = (mode_pill.width() + 1 + serve_pill.width() + 1 + close_pill.width()) as u16;
        let show_pills = rect.width > pills_w + 8;

        let (icon, mode_badge) = match self.session.source_kind() {
            SourceKind::Markdown => ("📝", "MD"),
            SourceKind::Html => (
                "🌐",
                if self.session.js_active {
                    "JS"
                } else {
                    "Static"
                },
            ),
        };
        let title_budget =
            rect.width
                .saturating_sub(2 + if show_pills { pills_w + 2 } else { 0 }) as usize;
        let header = format!(
            " {icon} {} · {} ",
            crate::ui::chrome::truncate_width(&self.title, 34),
            mode_badge
        );

        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .style(Style::default().bg(theme.bg_elevated).fg(theme.fg_primary))
            .title(Line::from(Span::styled(
                crate::ui::chrome::truncate_width(&header, title_budget),
                theme.title(true),
            )))
            .border_style(theme.border_style(true));
        let inner = block.inner(rect);
        frame.render_widget(block, rect);

        if show_pills {
            let mut px = rect.right().saturating_sub(pills_w + 1);
            for (label, btn, style) in [
                (
                    mode_pill,
                    ButtonId::HtmlToggleMode,
                    Style::default()
                        .fg(theme.accent_soft)
                        .bg(theme.bg_elevated)
                        .add_modifier(Modifier::BOLD),
                ),
                (
                    serve_pill,
                    ButtonId::HtmlServeBrowser,
                    Style::default()
                        .fg(theme.success)
                        .bg(theme.bg_elevated)
                        .add_modifier(Modifier::BOLD),
                ),
                (
                    close_pill,
                    ButtonId::ConfirmCancel,
                    Style::default().fg(theme.fg_primary).bg(theme.bg_elevated),
                ),
            ] {
                let w = label.width() as u16;
                frame.render_widget(
                    Paragraph::new(Span::styled(label, style)),
                    Rect::new(px, rect.y, w, 1),
                );
                hitmap.add_line(px, rect.y, w, HitTarget::Button(btn));
                px = px.saturating_add(w + 1);
            }
        }

        inner
    }

    fn draw_footer(
        &self,
        frame: &mut Frame,
        inner: Rect,
        footer_y: u16,
        controls_len: usize,
        theme: &Theme,
    ) {
        let footer_text = if self.session.editing_input.is_some() {
            " Editing text input · Type to edit · Backspace delete · Enter/Esc finish ".to_string()
        } else if let Some(ref st) = self.session.last_status {
            format!(" {st} ")
        } else {
            format!(
                " Tab/Shift+Tab Focus ({controls_len} controls) · Enter/Click Activate · j/k/Wheel Scroll · m Mode · o Serve · Esc Close "
            )
        };
        frame.render_widget(
            Paragraph::new(Span::styled(
                crate::ui::chrome::truncate_width(&footer_text, inner.width as usize),
                Style::default().fg(theme.fg_muted).bg(theme.bg_header),
            ))
            .style(Style::default().bg(theme.bg_header)),
            Rect::new(inner.x, footer_y, inner.width, 1),
        );
    }
}
