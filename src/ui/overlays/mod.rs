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

use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::Style,
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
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
    ThemePicker(Box<bitefoundry_theme::ThemePickerState>),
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
            Overlay::ThemePicker(picker) => match action {
                Action::Quit | Action::QuitConfirm => OverlayOutcome::NotHandled,
                Action::MoveUp | Action::PrevFocus => {
                    if let Some(entry) = picker.move_up() {
                        OverlayOutcome::Dispatch(Action::PreviewTheme(Box::new(
                            entry.tokens.clone(),
                        )))
                    } else {
                        OverlayOutcome::Handled
                    }
                }
                Action::MoveDown | Action::Tab => {
                    if let Some(entry) = picker.move_down() {
                        OverlayOutcome::Dispatch(Action::PreviewTheme(Box::new(
                            entry.tokens.clone(),
                        )))
                    } else {
                        OverlayOutcome::Handled
                    }
                }
                Action::Input('k') if !picker.filter_active => {
                    if let Some(entry) = picker.move_up() {
                        OverlayOutcome::Dispatch(Action::PreviewTheme(Box::new(
                            entry.tokens.clone(),
                        )))
                    } else {
                        OverlayOutcome::Handled
                    }
                }
                Action::Input('j') if !picker.filter_active => {
                    if let Some(entry) = picker.move_down() {
                        OverlayOutcome::Dispatch(Action::PreviewTheme(Box::new(
                            entry.tokens.clone(),
                        )))
                    } else {
                        OverlayOutcome::Handled
                    }
                }
                Action::PageUp => {
                    if let Some(entry) = picker.page_up(8) {
                        OverlayOutcome::Dispatch(Action::PreviewTheme(Box::new(
                            entry.tokens.clone(),
                        )))
                    } else {
                        OverlayOutcome::Handled
                    }
                }
                Action::PageDown => {
                    if let Some(entry) = picker.page_down(8) {
                        OverlayOutcome::Dispatch(Action::PreviewTheme(Box::new(
                            entry.tokens.clone(),
                        )))
                    } else {
                        OverlayOutcome::Handled
                    }
                }
                Action::CursorHome | Action::ScrollTop => {
                    if let Some(entry) = picker.page_up(picker.filtered.len().max(1)) {
                        OverlayOutcome::Dispatch(Action::PreviewTheme(Box::new(
                            entry.tokens.clone(),
                        )))
                    } else {
                        OverlayOutcome::Handled
                    }
                }
                Action::CursorEnd | Action::ScrollBottom => {
                    if let Some(entry) = picker.page_down(picker.filtered.len().max(1)) {
                        OverlayOutcome::Dispatch(Action::PreviewTheme(Box::new(
                            entry.tokens.clone(),
                        )))
                    } else {
                        OverlayOutcome::Handled
                    }
                }
                Action::Input('g') if !picker.filter_active => {
                    if let Some(entry) = picker.page_up(picker.filtered.len().max(1)) {
                        OverlayOutcome::Dispatch(Action::PreviewTheme(Box::new(
                            entry.tokens.clone(),
                        )))
                    } else {
                        OverlayOutcome::Handled
                    }
                }
                Action::Input('G') if !picker.filter_active => {
                    if let Some(entry) = picker.page_down(picker.filtered.len().max(1)) {
                        OverlayOutcome::Dispatch(Action::PreviewTheme(Box::new(
                            entry.tokens.clone(),
                        )))
                    } else {
                        OverlayOutcome::Handled
                    }
                }
                Action::MouseScroll { delta, .. } => {
                    let entry = if *delta < 0 {
                        picker.page_up(delta.unsigned_abs() as usize)
                    } else if *delta > 0 {
                        picker.page_down(*delta as usize)
                    } else {
                        None
                    };
                    if let Some(entry) = entry {
                        OverlayOutcome::Dispatch(Action::PreviewTheme(Box::new(
                            entry.tokens.clone(),
                        )))
                    } else {
                        OverlayOutcome::Handled
                    }
                }
                Action::Input('/') if !picker.filter_active => {
                    picker.filter_active = true;
                    OverlayOutcome::Handled
                }
                Action::Backspace if picker.filter_active || !picker.query.is_empty() => {
                    if let Some(entry) = picker.pop_filter_char() {
                        OverlayOutcome::Dispatch(Action::PreviewTheme(Box::new(
                            entry.tokens.clone(),
                        )))
                    } else {
                        OverlayOutcome::Handled
                    }
                }
                Action::Input(c) if picker.filter_active => {
                    if let Some(entry) = picker.push_filter_char(*c) {
                        OverlayOutcome::Dispatch(Action::PreviewTheme(Box::new(
                            entry.tokens.clone(),
                        )))
                    } else {
                        OverlayOutcome::Handled
                    }
                }
                Action::Paste(text) if picker.filter_active => {
                    let mut last_tokens = None;
                    for ch in text.chars().filter(|c| !matches!(c, '\r' | '\n')) {
                        if let Some(entry) = picker.push_filter_char(ch) {
                            last_tokens = Some(entry.tokens.clone());
                        }
                    }
                    if let Some(tokens) = last_tokens {
                        OverlayOutcome::Dispatch(Action::PreviewTheme(Box::new(tokens)))
                    } else {
                        OverlayOutcome::Handled
                    }
                }
                Action::Activate | Action::OverlaySubmit => {
                    if let Some(entry) = picker.confirm() {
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
                Action::CloseOverlay => {
                    if picker.filter_active || !picker.query.is_empty() {
                        if let Some(entry) = picker.clear_filter() {
                            OverlayOutcome::Dispatch(Action::PreviewTheme(Box::new(
                                entry.tokens.clone(),
                            )))
                        } else {
                            OverlayOutcome::Handled
                        }
                    } else {
                        let fallback = picker.original_entry().map(|e| Box::new(e.tokens.clone()));
                        OverlayOutcome::CloseAndDispatch(Action::RevertTheme(fallback))
                    }
                }
                Action::Input('q') if !picker.filter_active => {
                    let fallback = picker.original_entry().map(|e| Box::new(e.tokens.clone()));
                    OverlayOutcome::CloseAndDispatch(Action::RevertTheme(fallback))
                }
                _ => OverlayOutcome::Handled,
            },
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

/// Formats [`crate::ui::action::NOTION_ACTIONS`] into two balanced `?` Help columns
/// for [`HelpOverlay::draw`] and cross-verification tests.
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
        let theme = &ui.theme;
        let rect = centered_rect(
            area,
            area.width.saturating_sub(6).min(96),
            area.height.saturating_sub(3).min(28),
        );
        bitefoundry_tui_chrome::clear_box_area(frame.buffer_mut(), rect);
        hitmap.add(rect, HitTarget::OverlayBody);

        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .style(Style::default().bg(theme.bg_elevated).fg(theme.fg))
            .title(Line::from(Span::styled(
                " @bitefoundry/notion · Keyboard Shortcuts · Esc Close ",
                theme.title(true),
            )))
            .border_style(theme.border_style(true));
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        if inner.width == 0 || inner.height == 0 {
            return;
        }

        let columns = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(inner);

        let col_lines = build_help_columns(ui, [columns[0].width, columns[1].width]);
        for (col_idx, lines) in col_lines.into_iter().enumerate() {
            let target = columns[col_idx];
            if target.width == 0 {
                continue;
            }
            frame.render_widget(Paragraph::new(lines), target);
        }
    }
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

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use tokio::sync::{mpsc, watch};

    use super::*;
    use crate::{
        auth::AuthManager,
        config::{AppConfig, WorkspaceProfile},
        models::{DatabaseViewMode, NotionMediaRef, NotionPage, NotionPageDetail},
        notion::NotionClient,
        storage::Storage,
        sync::{FocusTarget, SyncController},
        ui::{
            app::Focus,
            event::key_to_action,
            overlays::{
                context_menu::ContextTarget, file_picker::FilePickerMode, links::ExtractedLink,
            },
        },
    };

    fn test_app_and_ui() -> (AppState, UiState) {
        let cfg = AppConfig {
            workspaces: (0..5)
                .map(|i| WorkspaceProfile {
                    name: format!("ws-{i}"),
                    workspace_id: format!("wid-{i}"),
                    workspace_name: format!("Workspace {i}"),
                    auth_mode: "integration".into(),
                    ..Default::default()
                })
                .collect(),
            active_workspace: "ws-0".into(),
            ..Default::default()
        };

        let auth = AuthManager::from_token(cfg.clone(), "ntn_test_token");
        let client = NotionClient::new(&cfg, auth.clone()).unwrap();
        let storage = Storage::open_in_memory().unwrap();
        let (focus_tx, _focus_rx) = watch::channel(FocusTarget::default());
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        let (ui_tx, _ui_rx) = mpsc::unbounded_channel();
        let sync_ctrl = SyncController::from_channels(focus_tx, cmd_tx);

        let ui = UiState::from_config(&cfg);
        let mut app = AppState::new(cfg, auth, client, storage, sync_ctrl, ui_tx);

        let pages: Vec<_> = (0..6)
            .map(|i| NotionPage {
                id: format!("page-{i}"),
                workspace_id: app.workspace_id.clone(),
                title: format!("Page {i}"),
                ..Default::default()
            })
            .collect();

        app.pages = pages.iter().map(Into::into).collect();

        let media = (0..6)
            .map(|i| NotionMediaRef {
                block_id: format!("blk-{i}"),
                url: format!("https://example.com/media-{i}.png"),
                display_name: format!("image-{i}.png"),
                mime_type: "image/png".into(),
                is_image: true,
            })
            .collect();
        app.active_page_detail = Some(NotionPageDetail {
            page: pages[0].clone(),
            blocks: Vec::new(),
            comments: Vec::new(),
            comments_error: None,
            markdown: String::new(),
            media,
        });

        (app, ui)
    }

    fn wheel(delta: i16) -> Action {
        Action::MouseScroll {
            delta,
            column: 20,
            row: 10,
        }
    }

    #[test]
    fn test_mouse_scroll_navigates_all_list_and_menu_overlays_without_wrapping() {
        let (app, ui) = test_app_and_ui();

        // 1. ContextMenu (PageCanvas has 11 items)
        let mut ctx = Overlay::context_menu(ContextMenu::build(
            ContextTarget::PageCanvas,
            (4, 4),
            &context_menu::ContextMenuInput::default(),
        ));
        let ctx_len = match &ctx {
            Overlay::ContextMenu(m) => m.items.len(),
            _ => unreachable!(),
        };
        assert!(ctx_len >= 6);
        assert_eq!(ctx.handle(&wheel(3), &app, &ui), OverlayOutcome::Handled);
        assert!(matches!(&ctx, Overlay::ContextMenu(m) if m.selected == 3));
        assert_eq!(ctx.handle(&wheel(100), &app, &ui), OverlayOutcome::Handled);
        assert!(matches!(&ctx, Overlay::ContextMenu(m) if m.selected == ctx_len - 1));
        assert_eq!(ctx.handle(&wheel(3), &app, &ui), OverlayOutcome::Handled);
        assert!(matches!(&ctx, Overlay::ContextMenu(m) if m.selected == ctx_len - 1));
        assert_eq!(ctx.handle(&wheel(-3), &app, &ui), OverlayOutcome::Handled);
        assert!(matches!(&ctx, Overlay::ContextMenu(m) if m.selected == ctx_len - 4));
        assert_eq!(ctx.handle(&wheel(-100), &app, &ui), OverlayOutcome::Handled);
        assert!(matches!(&ctx, Overlay::ContextMenu(m) if m.selected == 0));
        assert_eq!(ctx.handle(&wheel(-3), &app, &ui), OverlayOutcome::Handled);
        assert!(matches!(&ctx, Overlay::ContextMenu(m) if m.selected == 0));

        // 2. CommandPalette (6 pages + registry workspace commands)
        let mut palette = CommandPalette::new();
        let palette_max = 6 + crate::ui::action::NOTION_ACTIONS
            .all()
            .iter()
            .filter(|d| !matches!(d.id, crate::ui::action::NotionActionId::OpenCommandPalette))
            .count()
            - 1;
        assert_eq!(
            palette.handle(&wheel(3), &app, &ui),
            OverlayOutcome::Handled
        );
        assert_eq!(palette.selected, 3);
        assert_eq!(
            palette.handle(&Action::PageDown, &app, &ui),
            OverlayOutcome::Handled
        );
        assert_eq!(palette.selected, 8);
        assert_eq!(
            palette.handle(&wheel(100), &app, &ui),
            OverlayOutcome::Handled
        );
        assert_eq!(palette.selected, palette_max);
        assert_eq!(
            palette.handle(&wheel(3), &app, &ui),
            OverlayOutcome::Handled
        );
        assert_eq!(palette.selected, palette_max);
        assert_eq!(
            palette.handle(&wheel(-3), &app, &ui),
            OverlayOutcome::Handled
        );
        assert_eq!(palette.selected, palette_max - 3);
        assert_eq!(
            palette.handle(&wheel(-100), &app, &ui),
            OverlayOutcome::Handled
        );
        assert_eq!(palette.selected, 0);
        assert_eq!(
            palette.handle(&wheel(-3), &app, &ui),
            OverlayOutcome::Handled
        );
        assert_eq!(palette.selected, 0);

        // 3. SearchOverlay (6 pages)
        let mut search = SearchOverlay::default();
        assert_eq!(search.handle(&wheel(3), &app), OverlayOutcome::Handled);
        assert_eq!(search.selected, 3);
        assert_eq!(search.handle(&wheel(100), &app), OverlayOutcome::Handled);
        assert_eq!(search.selected, 5);
        assert_eq!(search.handle(&wheel(3), &app), OverlayOutcome::Handled);
        assert_eq!(search.selected, 5);
        assert_eq!(search.handle(&wheel(-3), &app), OverlayOutcome::Handled);
        assert_eq!(search.selected, 2);
        assert_eq!(search.handle(&wheel(-100), &app), OverlayOutcome::Handled);
        assert_eq!(search.selected, 0);
        assert_eq!(search.handle(&wheel(-3), &app), OverlayOutcome::Handled);
        assert_eq!(search.selected, 0);

        // 4. FilePickerOverlay (both Browse and ZoxideJump modes)
        let tmp = tempfile::tempdir().unwrap();
        let mut zoxide_dirs = Vec::new();
        for i in 0..6 {
            let sub = tmp.path().join(format!("dir-{i}"));
            std::fs::create_dir(&sub).unwrap();
            zoxide_dirs.push(sub);
        }
        let mut picker = FilePickerOverlay::new_in_dir(tmp.path().to_path_buf());
        assert_eq!(picker.mode, FilePickerMode::Browse);
        assert_eq!(picker.handle(&wheel(3)), OverlayOutcome::Handled);
        assert_eq!(picker.selected, 3);
        assert_eq!(picker.handle(&wheel(100)), OverlayOutcome::Handled);
        assert_eq!(picker.selected, 5);
        assert_eq!(picker.handle(&wheel(3)), OverlayOutcome::Handled);
        assert_eq!(picker.selected, 5);
        assert_eq!(picker.handle(&wheel(-3)), OverlayOutcome::Handled);
        assert_eq!(picker.selected, 2);
        assert_eq!(picker.handle(&wheel(-100)), OverlayOutcome::Handled);
        assert_eq!(picker.selected, 0);
        assert_eq!(picker.handle(&wheel(-3)), OverlayOutcome::Handled);
        assert_eq!(picker.selected, 0);

        picker.enter_zoxide_with_dirs(zoxide_dirs);
        assert_eq!(picker.mode, FilePickerMode::ZoxideJump);
        assert_eq!(picker.handle(&wheel(3)), OverlayOutcome::Handled);
        assert_eq!(picker.zoxide_selected, 3);
        assert_eq!(picker.handle(&wheel(100)), OverlayOutcome::Handled);
        assert_eq!(picker.zoxide_selected, 5);
        assert_eq!(picker.handle(&wheel(3)), OverlayOutcome::Handled);
        assert_eq!(picker.zoxide_selected, 5);
        assert_eq!(picker.handle(&wheel(-3)), OverlayOutcome::Handled);
        assert_eq!(picker.zoxide_selected, 2);
        assert_eq!(picker.handle(&wheel(-100)), OverlayOutcome::Handled);
        assert_eq!(picker.zoxide_selected, 0);
        assert_eq!(picker.handle(&wheel(-3)), OverlayOutcome::Handled);
        assert_eq!(picker.zoxide_selected, 0);

        // 5. LinkExtractorOverlay (6 links)
        let mut links = LinkExtractorOverlay {
            context_title: "Test Page".into(),
            links: (0..6)
                .map(|i| ExtractedLink {
                    label: format!("Link {i}"),
                    url: format!("https://example.com/{i}"),
                })
                .collect(),
            selected: 0,
        };
        assert_eq!(links.handle(&wheel(3)), OverlayOutcome::Handled);
        assert_eq!(links.selected, 3);
        assert_eq!(links.handle(&wheel(100)), OverlayOutcome::Handled);
        assert_eq!(links.selected, 5);
        assert_eq!(links.handle(&wheel(3)), OverlayOutcome::Handled);
        assert_eq!(links.selected, 5);
        assert_eq!(links.handle(&wheel(-3)), OverlayOutcome::Handled);
        assert_eq!(links.selected, 2);
        assert_eq!(links.handle(&wheel(-100)), OverlayOutcome::Handled);
        assert_eq!(links.selected, 0);
        assert_eq!(links.handle(&wheel(-3)), OverlayOutcome::Handled);
        assert_eq!(links.selected, 0);

        // 6. AttachmentsState (6 media items)
        let mut attachments = AttachmentsState::default();
        assert_eq!(attachments.handle(&wheel(3), &app), OverlayOutcome::Handled);
        assert_eq!(attachments.selected, 3);
        assert_eq!(
            attachments.handle(&wheel(100), &app),
            OverlayOutcome::Handled
        );
        assert_eq!(attachments.selected, 5);
        assert_eq!(attachments.handle(&wheel(3), &app), OverlayOutcome::Handled);
        assert_eq!(attachments.selected, 5);
        assert_eq!(
            attachments.handle(&wheel(-3), &app),
            OverlayOutcome::Handled
        );
        assert_eq!(attachments.selected, 2);
        assert_eq!(
            attachments.handle(&wheel(-100), &app),
            OverlayOutcome::Handled
        );
        assert_eq!(attachments.selected, 0);
        assert_eq!(
            attachments.handle(&wheel(-3), &app),
            OverlayOutcome::Handled
        );
        assert_eq!(attachments.selected, 0);

        // 7. SettingsState (7 settings)
        let mut settings = SettingsState::default();
        assert_eq!(settings.handle(&wheel(3), &app), OverlayOutcome::Handled);
        assert_eq!(settings.selected, 3);
        assert_eq!(settings.handle(&wheel(100), &app), OverlayOutcome::Handled);
        assert_eq!(settings.selected, 6);
        assert_eq!(settings.handle(&wheel(3), &app), OverlayOutcome::Handled);
        assert_eq!(settings.selected, 6);
        assert_eq!(settings.handle(&wheel(-3), &app), OverlayOutcome::Handled);
        assert_eq!(settings.selected, 3);
        assert_eq!(settings.handle(&wheel(-100), &app), OverlayOutcome::Handled);
        assert_eq!(settings.selected, 0);
        assert_eq!(settings.handle(&wheel(-3), &app), OverlayOutcome::Handled);
        assert_eq!(settings.selected, 0);

        // 8. WorkspaceSwitcherOverlay (5 workspaces)
        let mut ws = WorkspaceSwitcherOverlay::default();
        assert_eq!(ws.handle(&wheel(3), &app), OverlayOutcome::Handled);
        assert_eq!(ws.selected, 3);
        assert_eq!(ws.handle(&wheel(100), &app), OverlayOutcome::Handled);
        assert_eq!(ws.selected, 4);
        assert_eq!(ws.handle(&wheel(3), &app), OverlayOutcome::Handled);
        assert_eq!(ws.selected, 4);
        assert_eq!(ws.handle(&wheel(-3), &app), OverlayOutcome::Handled);
        assert_eq!(ws.selected, 1);
        assert_eq!(ws.handle(&wheel(-100), &app), OverlayOutcome::Handled);
        assert_eq!(ws.selected, 0);
        assert_eq!(ws.handle(&wheel(-3), &app), OverlayOutcome::Handled);
        assert_eq!(ws.selected, 0);
    }

    #[test]
    fn test_help_links_and_attachments_shortcut_keys_end_to_end() {
        let (app, ui) = test_app_and_ui();

        // '?' closes HelpOverlay through key_to_action -> Overlay::handle
        let mut help = Overlay::help();
        let help_action = key_to_action(
            KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE),
            Focus::Overlay,
            &ui.keymap,
            help.accepts_text(),
            false,
            DatabaseViewMode::Table,
        )
        .expect("'?' should produce an action in Help overlay");
        assert_eq!(help_action, Action::Input('?'));
        assert_eq!(help.handle(&help_action, &app, &ui), OverlayOutcome::Close);

        // 'y' copies selected URL in LinkExtractorOverlay through key_to_action -> Overlay::handle
        let mut links = Overlay::links(LinkExtractorOverlay {
            context_title: "Roadmap".into(),
            links: vec![ExtractedLink {
                label: "Docs".into(),
                url: "https://notion.so/docs".into(),
            }],
            selected: 0,
        });
        let copy_action = key_to_action(
            KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE),
            Focus::Overlay,
            &ui.keymap,
            links.accepts_text(),
            false,
            DatabaseViewMode::Table,
        )
        .expect("'y' should produce an action in Links overlay");
        assert_eq!(copy_action, Action::Input('y'));
        assert_eq!(
            links.handle(&copy_action, &app, &ui),
            OverlayOutcome::Dispatch(Action::CopyUrlToClipboard("https://notion.so/docs".into()))
        );

        // 'v' opens ImagePreview from Attachments overlay through key_to_action -> Overlay::handle
        let mut attachments = Overlay::attachments();
        let preview_action = key_to_action(
            KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE),
            Focus::Overlay,
            &ui.keymap,
            attachments.accepts_text(),
            false,
            DatabaseViewMode::Table,
        )
        .expect("'v' should produce an action in Attachments overlay");
        assert_eq!(preview_action, Action::Input('v'));
        assert_eq!(
            attachments.handle(&preview_action, &app, &ui),
            OverlayOutcome::CloseAndDispatch(Action::OpenImagePreviewAt(0))
        );
    }

    #[test]
    fn test_theme_picker_live_preview_filter_apply_and_esc_revert() {
        let (mut app, mut ui) = test_app_and_ui();
        app.config.theme = crate::config::ThemePreset::CleanDark;
        app.config.theme_name = None;
        ui.theme = crate::ui::theme::Theme::clean_dark();
        let original_theme = ui.theme.clone();

        // Global shortcuts `Ctrl+T` and `T` both resolve to ThemePicker outside text input.
        assert_eq!(
            key_to_action(
                KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
                Focus::Canvas,
                &ui.keymap,
                false,
                false,
                DatabaseViewMode::Table,
            ),
            Some(Action::OpenOverlay(OverlayKind::ThemePicker))
        );
        assert_eq!(
            key_to_action(
                KeyEvent::new(KeyCode::Char('T'), KeyModifiers::SHIFT),
                Focus::Canvas,
                &ui.keymap,
                false,
                false,
                DatabaseViewMode::Table,
            ),
            Some(Action::OpenOverlay(OverlayKind::ThemePicker))
        );

        // Open ThemePicker via Settings row 0 (`Enter`).
        crate::ui::action::dispatch(
            Action::OpenOverlay(OverlayKind::Settings),
            &mut app,
            &mut ui,
        );
        assert_eq!(
            ui.overlays.last().map(Overlay::kind),
            Some(OverlayKind::Settings)
        );
        crate::ui::action::dispatch(Action::Activate, &mut app, &mut ui);
        assert_eq!(
            ui.overlays.last().map(Overlay::kind),
            Some(OverlayKind::ThemePicker)
        );

        // Navigate down (`j`) live-previews another theme without mutating config.
        crate::ui::action::dispatch(Action::Input('j'), &mut app, &mut ui);
        assert_ne!(ui.theme, original_theme);
        assert_eq!(app.config.theme_name, None);

        // Filter with `/` + "drac" live-previews Dracula.
        crate::ui::action::dispatch(Action::Input('/'), &mut app, &mut ui);
        for ch in ['d', 'r', 'a', 'c'] {
            crate::ui::action::dispatch(Action::Input(ch), &mut app, &mut ui);
        }
        assert_eq!(
            ui.theme,
            crate::ui::theme::Theme::from_tokens(&bitefoundry_theme::dracula())
        );

        // First Esc clears the filter while keeping ThemePicker open.
        crate::ui::action::dispatch(Action::CloseOverlay, &mut app, &mut ui);
        assert_eq!(
            ui.overlays.last().map(Overlay::kind),
            Some(OverlayKind::ThemePicker)
        );

        // Second Esc closes ThemePicker and cleanly reverts to the exact original theme.
        crate::ui::action::dispatch(Action::CloseOverlay, &mut app, &mut ui);
        assert_eq!(
            ui.overlays.last().map(Overlay::kind),
            Some(OverlayKind::Settings)
        );
        assert_eq!(ui.theme, original_theme);
        assert_eq!(app.config.theme_name, None);

        // Re-open, filter for "default" (Terminal Inherit), and confirm with Enter.
        crate::ui::action::dispatch(Action::Activate, &mut app, &mut ui);
        crate::ui::action::dispatch(Action::Input('/'), &mut app, &mut ui);
        for ch in "default".chars() {
            crate::ui::action::dispatch(Action::Input(ch), &mut app, &mut ui);
        }
        crate::ui::action::dispatch(Action::Activate, &mut app, &mut ui);
        assert_eq!(app.config.theme_name.as_deref(), Some("default"));
        assert_eq!(ui.theme.bg_canvas, ratatui::style::Color::Reset);
        assert_eq!(ui.theme.bg_sidebar, ratatui::style::Color::Reset);
        assert!(!ui.theme.no_color);
        assert!(
            ui.toasts
                .latest()
                .is_some_and(|t| t.message.contains("Theme saved:")),
            "expected Theme saved toast"
        );
    }
}
