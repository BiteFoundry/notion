//! Overlay stack & HelpOverlay (`?`) for standalone `@bitefoundry/notion` TUI.

pub mod attachments;
pub mod command_palette;
pub mod confirm;
pub mod context_menu;
pub mod file_picker;
pub mod html_preview;
pub mod image_preview;
pub mod links;
pub mod notion_form;
pub mod path_input;
pub mod search;
pub mod settings;
pub mod workspace_switcher;

#[cfg(test)]
mod tests;

use std::cell::{Ref, RefCell};

use bitefoundry_theme::{ThemePickerOutcome, ThemePickerState};
use bitefoundry_tui_chrome::{render_help_modal, HelpModalConfig};
use ratatui::{
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::{Constraint, Direction, Layout, Rect},
    text::{Line, Span},
    Frame,
};

use crate::ui::{
    action::Action,
    app::{AppState, UiState},
    hitmap::{HitMap, HitTarget},
    overlays::{
        attachments::AttachmentsState, command_palette::CommandPalette, confirm::ConfirmDialog,
        context_menu::ContextMenu, file_picker::FilePickerOverlay,
        html_preview::HtmlPreviewOverlay, image_preview::ImagePreviewOverlay,
        links::LinkExtractorOverlay, notion_form::NotionFormOverlay, path_input::PathInputState,
        search::SearchOverlay, settings::SettingsState,
        workspace_switcher::WorkspaceSwitcherOverlay,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayKind {
    ContextMenu,
    CommandPalette,
    WorkspaceSwitcher,
    Settings,
    ThemePicker,
    Search,
    Attachments,
    PathInput,
    FilePicker,
    Links,
    NotionForm,
    ImagePreview,
    HtmlPreview,
    Help,
    Confirm,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayOutcome {
    Handled,
    Close,
    Dispatch(Action),
    CloseAndDispatch(Action),
    NotHandled,
}

#[derive(Debug)]
pub enum Overlay {
    ContextMenu(ContextMenu),
    CommandPalette(CommandPalette),
    WorkspaceSwitcher(WorkspaceSwitcherOverlay),
    Settings(SettingsState),
    ThemePicker(Box<ThemePickerState>),
    Search(SearchOverlay),
    Attachments(AttachmentsState),
    PathInput(PathInputState),
    FilePicker(FilePickerOverlay),
    Links(LinkExtractorOverlay),
    NotionForm(NotionFormOverlay),
    ImagePreview(ImagePreviewOverlay),
    HtmlPreview(Box<HtmlPreviewOverlay>),
    Help(HelpOverlay),
    Confirm(ConfirmDialog),
}

impl Overlay {
    pub fn kind(&self) -> OverlayKind {
        match self {
            Overlay::ContextMenu(_) => OverlayKind::ContextMenu,
            Overlay::CommandPalette(_) => OverlayKind::CommandPalette,
            Overlay::WorkspaceSwitcher(_) => OverlayKind::WorkspaceSwitcher,
            Overlay::Settings(_) => OverlayKind::Settings,
            Overlay::ThemePicker(_) => OverlayKind::ThemePicker,
            Overlay::Search(_) => OverlayKind::Search,
            Overlay::Attachments(_) => OverlayKind::Attachments,
            Overlay::PathInput(_) => OverlayKind::PathInput,
            Overlay::FilePicker(_) => OverlayKind::FilePicker,
            Overlay::Links(_) => OverlayKind::Links,
            Overlay::NotionForm(_) => OverlayKind::NotionForm,
            Overlay::ImagePreview(_) => OverlayKind::ImagePreview,
            Overlay::HtmlPreview(_) => OverlayKind::HtmlPreview,
            Overlay::Help(_) => OverlayKind::Help,
            Overlay::Confirm(_) => OverlayKind::Confirm,
        }
    }

    pub fn accepts_text(&self) -> bool {
        match self {
            Overlay::Search(_)
            | Overlay::CommandPalette(_)
            | Overlay::PathInput(_)
            | Overlay::FilePicker(_) => true,
            Overlay::NotionForm(form) => form.accepts_text(),
            Overlay::HtmlPreview(html) => html.accepts_text(),
            Overlay::ThemePicker(picker) => picker.filter_active,
            _ => false,
        }
    }

    pub fn context_menu(menu: ContextMenu) -> Self {
        Overlay::ContextMenu(menu)
    }

    pub fn command_palette() -> Self {
        Overlay::CommandPalette(CommandPalette::new())
    }

    pub fn workspace_switcher() -> Self {
        Overlay::WorkspaceSwitcher(WorkspaceSwitcherOverlay::default())
    }

    pub fn settings() -> Self {
        Overlay::Settings(SettingsState::default())
    }

    pub fn search() -> Self {
        Overlay::Search(SearchOverlay::default())
    }

    pub fn attachments() -> Self {
        Overlay::Attachments(AttachmentsState::default())
    }

    pub fn path_input() -> Self {
        Overlay::PathInput(PathInputState::new())
    }

    pub fn file_picker() -> Self {
        Overlay::FilePicker(FilePickerOverlay::new())
    }

    pub fn links(overlay: LinkExtractorOverlay) -> Self {
        Overlay::Links(overlay)
    }

    pub fn notion_form(form: NotionFormOverlay) -> Self {
        Overlay::NotionForm(form)
    }

    pub fn html_preview(title: impl Into<String>, html: String) -> Self {
        Overlay::HtmlPreview(Box::new(HtmlPreviewOverlay::new(title, html)))
    }

    pub fn markdown_preview(title: impl Into<String>, markdown: String) -> Self {
        Overlay::HtmlPreview(Box::new(HtmlPreviewOverlay::new_markdown(title, markdown)))
    }

    pub fn help() -> Self {
        Overlay::Help(HelpOverlay)
    }

    pub fn confirm(message: impl Into<String>, on_confirm: Option<Action>) -> Self {
        Overlay::Confirm(ConfirmDialog::new(message, on_confirm))
    }

    pub fn confirm_destructive(
        title: impl Into<String>,
        summary: impl Into<String>,
        blast_radius: Vec<(String, String)>,
        on_confirm: Option<Action>,
    ) -> Self {
        Overlay::Confirm(ConfirmDialog::destructive(
            title,
            summary,
            blast_radius,
            on_confirm,
        ))
    }

    pub fn handle(&mut self, action: &Action, app: &AppState, ui: &UiState) -> OverlayOutcome {
        match self {
            Overlay::ContextMenu(menu) => match action {
                Action::MoveUp | Action::Input('k') => {
                    menu.prev();
                    OverlayOutcome::Handled
                }
                Action::MoveDown | Action::Input('j') => {
                    menu.next();
                    OverlayOutcome::Handled
                }
                Action::PageUp => {
                    menu.scroll_by(-5);
                    OverlayOutcome::Handled
                }
                Action::PageDown => {
                    menu.scroll_by(5);
                    OverlayOutcome::Handled
                }
                Action::CursorHome | Action::ScrollTop | Action::Input('g') => {
                    menu.selected = 0;
                    OverlayOutcome::Handled
                }
                Action::CursorEnd | Action::ScrollBottom | Action::Input('G') => {
                    menu.selected = menu.items.len().saturating_sub(1);
                    OverlayOutcome::Handled
                }
                Action::MouseScroll { delta, .. } => {
                    menu.scroll_by(*delta as isize);
                    OverlayOutcome::Handled
                }
                Action::Activate | Action::OverlaySubmit => menu.activate(),
                Action::RightClick { col, row } => {
                    OverlayOutcome::CloseAndDispatch(Action::RightClick {
                        col: *col,
                        row: *row,
                    })
                }
                Action::OpenContextMenu { col, row } => {
                    OverlayOutcome::CloseAndDispatch(Action::OpenContextMenu {
                        col: *col,
                        row: *row,
                    })
                }
                Action::CloseOverlay | Action::Input('q') => OverlayOutcome::Close,
                Action::Quit | Action::QuitConfirm => OverlayOutcome::NotHandled,
                _ => OverlayOutcome::Handled,
            },
            Overlay::CommandPalette(palette) => match action {
                Action::Tab => palette.handle(&Action::MoveDown, app, ui),
                Action::PrevFocus => palette.handle(&Action::MoveUp, app, ui),
                other => palette.handle(other, app, ui),
            },
            Overlay::WorkspaceSwitcher(ws) => ws.handle(action, app),
            Overlay::Settings(settings) => match action {
                Action::Tab => settings.handle(&Action::MoveDown, app),
                Action::PrevFocus => settings.handle(&Action::MoveUp, app),
                other => settings.handle(other, app),
            },
            Overlay::ThemePicker(picker) => handle_theme_picker_action(picker, action),
            Overlay::Search(search) => search.handle(action, app),
            Overlay::Attachments(tray) => tray.handle(action, app),
            Overlay::PathInput(input) => input.handle(action),
            Overlay::FilePicker(picker) => picker.handle(action),
            Overlay::Links(links) => links.handle(action),
            Overlay::NotionForm(form) => form.handle(action),
            Overlay::ImagePreview(preview) => preview.handle(action),
            Overlay::HtmlPreview(html) => html.handle(action),
            Overlay::Help(_) => match action {
                Action::CloseOverlay
                | Action::Activate
                | Action::Input('q')
                | Action::Input('?') => OverlayOutcome::Close,
                Action::Quit | Action::QuitConfirm => OverlayOutcome::NotHandled,
                _ => OverlayOutcome::Handled,
            },
            Overlay::Confirm(dialog) => dialog.handle(action),
        }
    }

    pub fn select(&mut self, index: usize) {
        match self {
            Overlay::ContextMenu(menu) => menu.select(index),
            Overlay::CommandPalette(palette) => palette.select(index),
            Overlay::WorkspaceSwitcher(ws) => ws.select(index),
            Overlay::Settings(settings) => settings.select(index),
            Overlay::Search(search) => search.select(index),
            Overlay::Attachments(tray) => tray.select(index),
            Overlay::FilePicker(picker) => picker.select(index),
            Overlay::Links(links) => links.select(index),
            Overlay::NotionForm(form) => form.select(index),
            Overlay::ImagePreview(_)
            | Overlay::HtmlPreview(_)
            | Overlay::ThemePicker(_)
            | Overlay::PathInput(_)
            | Overlay::Help(_)
            | Overlay::Confirm(_) => {}
        }
    }

    pub fn draw(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        app: &AppState,
        ui: &mut UiState,
        hitmap: &mut HitMap,
    ) -> Option<(u16, u16)> {
        match self {
            Overlay::ContextMenu(menu) => {
                menu.draw(frame, area, ui, hitmap);
                None
            }
            Overlay::CommandPalette(palette) => {
                palette.draw(frame, area, app, ui, hitmap);
                None
            }
            Overlay::WorkspaceSwitcher(ws) => {
                ws.draw(frame, area, app, ui, hitmap);
                None
            }
            Overlay::Settings(settings) => {
                settings.draw(frame, area, app, ui, hitmap);
                None
            }
            Overlay::ThemePicker(picker) => {
                let tokens = ui.theme.to_tokens();
                let layout = bitefoundry_theme::draw_theme_picker_layout(
                    frame,
                    area,
                    picker,
                    &tokens,
                    ui.theme_picker_hover,
                );
                if layout.modal_area.width > 0 && layout.modal_area.height > 0 {
                    hitmap.add(layout.modal_area, HitTarget::OverlayBody);
                }
                if layout.filter_area.width > 0 && layout.filter_area.height > 0 {
                    hitmap.add(layout.filter_area, HitTarget::ThemePickerFilter);
                }
                for &(filtered_idx, row_rect) in &layout.row_rects {
                    hitmap.add(row_rect, HitTarget::ThemePickerRow(filtered_idx));
                }
                ui.theme_picker_layout = layout;
                None
            }
            Overlay::Search(search) => {
                search.draw(frame, area, app, ui, hitmap);
                None
            }
            Overlay::Attachments(tray) => {
                tray.draw(frame, area, app, ui, hitmap);
                None
            }
            Overlay::PathInput(input) => {
                input.draw(frame, area, ui, hitmap);
                None
            }
            Overlay::FilePicker(picker) => {
                picker.draw(frame, area, ui, hitmap);
                None
            }
            Overlay::Links(links) => {
                links.draw(frame, area, ui, hitmap);
                None
            }
            Overlay::NotionForm(form) => {
                form.draw(frame, area, ui, hitmap);
                None
            }
            Overlay::ImagePreview(preview) => {
                preview.draw(frame, area, app, ui, hitmap);
                None
            }
            Overlay::HtmlPreview(html) => {
                html.draw(frame, area, app, ui, hitmap);
                None
            }
            Overlay::Help(help) => {
                help.draw(frame, area, ui, hitmap);
                None
            }
            Overlay::Confirm(dialog) => {
                dialog.draw(frame, area, ui, hitmap);
                None
            }
        }
    }
}

fn handle_theme_picker_action(picker: &mut ThemePickerState, action: &Action) -> OverlayOutcome {
    match action {
        Action::Quit | Action::QuitConfirm => OverlayOutcome::NotHandled,
        Action::MouseScroll { delta, .. } => {
            let entry = if *delta < 0 {
                picker.page_up(delta.unsigned_abs() as usize)
            } else if *delta > 0 {
                picker.page_down(*delta as usize)
            } else {
                None
            };
            if let Some(entry) = entry {
                OverlayOutcome::Dispatch(Action::PreviewTheme(Box::new(entry.tokens.clone())))
            } else {
                OverlayOutcome::Handled
            }
        }
        Action::Paste(text) if picker.filter_active => {
            let outcome = picker.handle_paste(text);
            map_theme_picker_outcome(picker, outcome)
        }
        Action::Input('q') if !picker.filter_active => {
            let fallback = picker.original_entry().map(|e| Box::new(e.tokens.clone()));
            OverlayOutcome::CloseAndDispatch(Action::RevertTheme(fallback))
        }
        Action::Input('/') if !picker.filter_active => {
            picker.filter_active = true;
            OverlayOutcome::Handled
        }
        Action::Activate | Action::OverlaySubmit => {
            let outcome = picker.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            match outcome {
                ThemePickerOutcome::Confirmed(id) => {
                    if let Some(entry) = picker.entry_by_id(&id) {
                        OverlayOutcome::CloseAndDispatch(Action::ApplyTheme {
                            id: entry.id.clone(),
                            label: entry.label.clone(),
                            tokens: Box::new(entry.tokens.clone()),
                        })
                    } else {
                        let fallback = picker.original_entry().map(|e| Box::new(e.tokens.clone()));
                        OverlayOutcome::CloseAndDispatch(Action::RevertTheme(fallback))
                    }
                }
                _ => {
                    let fallback = picker.original_entry().map(|e| Box::new(e.tokens.clone()));
                    OverlayOutcome::CloseAndDispatch(Action::RevertTheme(fallback))
                }
            }
        }
        _ => {
            let key_code = match action {
                Action::MoveUp | Action::PrevFocus => Some(KeyCode::Up),
                Action::MoveDown | Action::Tab => Some(KeyCode::Down),
                Action::Input('k') if !picker.filter_active => Some(KeyCode::Up),
                Action::Input('j') if !picker.filter_active => Some(KeyCode::Down),
                Action::PageUp => Some(KeyCode::PageUp),
                Action::PageDown => Some(KeyCode::PageDown),
                Action::CursorHome | Action::ScrollTop => Some(KeyCode::Home),
                Action::CursorEnd | Action::ScrollBottom => Some(KeyCode::End),
                Action::Input('g') if !picker.filter_active => Some(KeyCode::Home),
                Action::Input('G') if !picker.filter_active => Some(KeyCode::End),
                Action::Backspace if picker.filter_active || !picker.query.is_empty() => {
                    Some(KeyCode::Backspace)
                }
                Action::Input(ch) if picker.filter_active => Some(KeyCode::Char(*ch)),
                Action::CloseOverlay => Some(KeyCode::Esc),
                _ => None,
            };
            let Some(code) = key_code else {
                return OverlayOutcome::Handled;
            };
            let outcome = picker.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
            map_theme_picker_outcome(picker, outcome)
        }
    }
}

fn map_theme_picker_outcome(
    picker: &ThemePickerState,
    outcome: ThemePickerOutcome,
) -> OverlayOutcome {
    match outcome {
        ThemePickerOutcome::PreviewChanged(id) => picker
            .entry_by_id(&id)
            .map(|entry| {
                OverlayOutcome::Dispatch(Action::PreviewTheme(Box::new(entry.tokens.clone())))
            })
            .unwrap_or(OverlayOutcome::Handled),
        ThemePickerOutcome::Confirmed(id) => {
            if let Some(entry) = picker.entry_by_id(&id) {
                OverlayOutcome::CloseAndDispatch(Action::ApplyTheme {
                    id: entry.id.clone(),
                    label: entry.label.clone(),
                    tokens: Box::new(entry.tokens.clone()),
                })
            } else {
                let fallback = picker.original_entry().map(|e| Box::new(e.tokens.clone()));
                OverlayOutcome::CloseAndDispatch(Action::RevertTheme(fallback))
            }
        }
        ThemePickerOutcome::Cancelled { .. } => {
            let fallback = picker.original_entry().map(|e| Box::new(e.tokens.clone()));
            OverlayOutcome::CloseAndDispatch(Action::RevertTheme(fallback))
        }
        ThemePickerOutcome::FilterChanged | ThemePickerOutcome::None => OverlayOutcome::Handled,
    }
}

/// Formats [`crate::ui::action::NOTION_ACTIONS`] into two balanced `?` Help columns
/// for cross-verification tests.
pub fn build_help_columns(ui: &UiState, col_widths: [u16; 2]) -> [Vec<Line<'static>>; 2] {
    let theme = &ui.theme;
    let groups = crate::ui::action::NOTION_ACTIONS.help_groups();
    let mid = groups.len().div_ceil(2);
    let slices = [
        &groups[..mid.min(groups.len())],
        &groups[mid.min(groups.len())..],
    ];
    std::array::from_fn(|col_idx| {
        let width = col_widths[col_idx];
        let mut lines: Vec<Line<'static>> = Vec::new();
        for (g_idx, (title, entries)) in slices[col_idx].iter().enumerate() {
            if g_idx > 0 {
                lines.push(Line::default());
            }
            lines.push(Line::from(Span::styled(
                format!(" {title}"),
                theme.title(true),
            )));
            for action in entries {
                if action.keys.is_empty() {
                    continue;
                }
                let key_str = action.keys.join(" ");
                let key_col = crate::ui::chrome::truncate_width(&key_str, 12);
                let pad =
                    13usize.saturating_sub(unicode_width::UnicodeWidthStr::width(key_col.as_str()));
                let desc_budget = (width as usize).saturating_sub(16).max(8);
                let desc = crate::ui::chrome::truncate_width(action.label, desc_budget);
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("  {key_col}{}", " ".repeat(pad)),
                        theme.accent_style(),
                    ),
                    Span::raw(desc),
                ]));
            }
        }
        lines
    })
}

#[derive(Debug, Clone, Default)]
pub struct HelpOverlay;

impl HelpOverlay {
    pub fn draw(&self, frame: &mut Frame, area: Rect, ui: &UiState, hitmap: &mut HitMap) {
        let ascii = ui.icons.is_ascii();
        let cfg = HelpModalConfig {
            title: if ascii {
                "@bitefoundry/notion | Keyboard Shortcuts | Esc Close"
            } else {
                "@bitefoundry/notion · Keyboard Shortcuts · Esc Close"
            },
            scroll: 0,
            two_column: true,
            ascii,
        };
        let rect = render_help_modal(
            frame.buffer_mut(),
            area,
            &crate::ui::action::NOTION_ACTIONS,
            &cfg,
            &ui.theme.styles,
        );
        if !rect.is_empty() {
            hitmap.add(rect, HitTarget::OverlayBody);
        }
    }
}

pub(crate) fn draw_modal_card(frame: &mut Frame, rect: Rect, title: &str, ui: &UiState) -> Rect {
    let mut fs = bitefoundry_tui_chrome::FrameStyles::from_semantic(&ui.theme.styles);
    fs.ascii = ui.icons.is_ascii();
    bitefoundry_tui_chrome::draw_elevated_card(frame.buffer_mut(), rect, title, None, &fs)
}

pub fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(area.width);
    let h = height.min(area.height);
    let vert = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(area.height.saturating_sub(h) / 2),
            Constraint::Length(h),
            Constraint::Min(0),
        ])
        .split(area);
    let horiz = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(area.width.saturating_sub(w) / 2),
            Constraint::Length(w),
            Constraint::Min(0),
        ])
        .split(vert[1]);
    horiz[1]
}

/// Quick Find / Search rows plus the `(query, pages_gen, dbs_gen, workspace_id)` they were built from.
type QueryCache<T> = RefCell<Option<((String, u64, u64, String), Vec<T>)>>;

/// Returns the cached rows, running `compute` only when the query, the page/database tree or the
/// workspace changed since they were built.
fn cached_query_rows<'a, T>(
    cache: &'a QueryCache<T>,
    query: &str,
    app: &AppState,
    compute: impl FnOnce() -> Vec<T>,
) -> Ref<'a, [T]> {
    let key = (
        query.to_string(),
        app.pages_gen,
        app.dbs_gen,
        app.workspace_id.clone(),
    );
    if cache.borrow().as_ref().is_none_or(|(k, _)| *k != key) {
        cache.replace(Some((key, compute())));
    }
    Ref::map(cache.borrow(), |c| {
        c.as_ref().map_or(&[][..], |(_, rows)| rows.as_slice())
    })
}

/// Moves a list selection by `delta` rows, clamping cleanly to `0..len.saturating_sub(1)`
/// without wrapping around.
pub(crate) fn scroll_selection_clamped(selected: usize, len: usize, delta: isize) -> usize {
    if len == 0 {
        return 0;
    }
    let max_idx = len - 1;
    let cur = selected.min(max_idx);
    if delta < 0 {
        cur.saturating_sub(delta.unsigned_abs())
    } else {
        cur.saturating_add(delta as usize).min(max_idx)
    }
}
