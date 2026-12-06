//! Action definitions & central Notion TUI action dispatcher (`src/ui/action/`).

mod editor;
mod mouse;
mod navigation;
mod overlays;
pub mod registry;

#[cfg(test)]
mod tests;

pub use registry::{leader_title, NotionActionId, NotionActionScope, NOTION_ACTIONS};

use std::path::PathBuf;

use crate::{
    config::ThemePreset,
    models::{DatabaseViewMode, NotionPage},
    sync::SyncCommand,
    ui::{
        app::{AppState, CanvasView, Focus, UiState},
        hitmap::HitTarget,
        overlays::{Overlay, OverlayKind, OverlayOutcome},
    },
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Noop,
    Quit,
    QuitConfirm,
    NextFocus,
    PrevFocus,
    SetFocus(Focus),
    SidebarCollapseOrPrevFocus,
    SidebarExpandOrNextFocus,
    MoveUp,
    MoveDown,
    CursorUp,
    CursorDown,
    CursorLeft,
    CursorRight,
    CursorHome,
    CursorEnd,
    PageUp,
    PageDown,
    ScrollTop,
    ScrollBottom,
    PreviewScrollDown,
    PreviewScrollUp,
    PreviewScrollHalfPageDown,
    PreviewScrollHalfPageUp,
    ToggleZoom,
    Unzoom,
    BeginLeader(char),
    CancelLeader,
    LeaderChord(char),
    GoSidebar,
    GoCanvas,
    GoDatabase,
    Activate,
    Tab,
    Input(char),
    Newline,
    SoftNewline,
    Backspace,
    Delete,
    Undo,
    Redo,
    Paste(String),
    PasteClipboard,
    OverlaySubmit,
    CloseOverlay,
    OpenOverlay(OverlayKind),
    OpenSearch,
    OpenFilePicker,
    OpenContextMenu {
        col: u16,
        row: u16,
    },
    RightClick {
        col: u16,
        row: u16,
    },
    OpenLinkExtractor,
    OpenImagePreview,
    OpenImagePreviewAt(usize),
    OpenHtmlPreview {
        title: String,
        html: String,
    },
    FetchHtmlPreview {
        title: String,
        url: String,
        block_id: Option<String>,
        page_id: Option<String>,
    },
    ServeActiveHtml,
    ShowToast(String),
    OpenQuickAppend,
    OpenPageEditor,
    OpenBlockEditor,
    ToggleEditorMode,
    FinishInlineEdit,
    CancelInlineEdit,
    SaveInlineEdit,
    OpenNewPageModal,
    OpenDbFilter,
    ConfirmArchivePage,
    ConfirmArchivePageById {
        id: String,
        title: String,
    },
    ArchiveActivePage,
    ArchivePageById(String),
    RequestExternalEditor,
    ToggleSidebar,
    TogglePageWidth,
    ToggleDensity,
    ToggleFavorite,
    ToggleSidebarFavorite {
        id: String,
        is_database: bool,
    },
    ToggleCommentsDrawer,
    ToggleShowLinkUrls,
    ToggleActiveBlock,
    ToggleBlockAt(usize),
    ActivateChildBlockAt(usize),
    SubmitCommentReply,
    SubmitSlashAppend(String),
    SubmitPageEdit(String),
    SubmitCreatePage {
        title: String,
        icon: Option<String>,
        body: String,
        in_database: bool,
    },
    ApplyDbFilter(String),
    SetDbViewMode(DatabaseViewMode),
    CycleDbSort,
    BoardPrevColumn,
    BoardNextColumn,
    BoardMoveCardNextColumn,
    NavigateBack,
    NavigateBreadcrumb(usize),
    OpenPageById(String),
    OpenDatabaseById(String),
    SwitchWorkspace(String),
    RefreshAll,
    /// Rescans the whole workspace, ignoring the last sync point, then reloads the tree.
    FullResync,
    OpenActiveInBrowser,
    OpenUrl(String),
    OpenMediaUrl {
        url: String,
        block_id: Option<String>,
        page_id: Option<String>,
    },
    CopyUrlToClipboard(String),
    CopySelectionOrMarkdown,
    /// Copies the committed mouse drag-text selection (`Ctrl+C` / `y`).
    CopyDragSelection,
    /// Drops the committed mouse drag-text selection (`Esc`).
    ClearDragSelection,
    CopyActiveLink,
    CopyActiveId,
    AttachFormFile(PathBuf),
    LoadPreviewImage,
    CycleImageProtocol,
    DownloadMedia(usize),
    SetTheme(ThemePreset),
    PreviewTheme(Box<bitefoundry_theme::ThemeTokens>),
    ApplyTheme {
        id: String,
        label: String,
        tokens: Box<bitefoundry_theme::ThemeTokens>,
    },
    RevertTheme(Option<Box<bitefoundry_theme::ThemeTokens>>),
    ToggleInlineImages,
    ToggleNotify,
    CycleSyncInterval,
    ToggleMouseCapture,
    MouseClick {
        target: HitTarget,
        col: u16,
        row: u16,
    },
    AltMouseClick {
        target: HitTarget,
        col: u16,
        row: u16,
    },
    MouseDrag {
        col: u16,
        row: u16,
    },
    MouseUp {
        col: u16,
        row: u16,
    },
    MouseMove {
        col: u16,
        row: u16,
    },
    MouseScroll {
        delta: i16,
        column: u16,
        row: u16,
    },
}

/// Dispatches an `Action` against `(AppState, UiState)`. Returns `true` if TUI should exit.
pub fn dispatch(action: Action, app: &mut AppState, ui: &mut UiState) -> bool {
    let overlays = ui.overlays.len();
    let quit = dispatch_action(action, app, ui);
    if ui.overlays.len() > overlays {
        ui.drag_selection.clear();
    }
    quit
}

fn dispatch_action(action: Action, app: &mut AppState, ui: &mut UiState) -> bool {
    if matches!(action, Action::Quit) {
        app.commit_and_sync_block_editor(ui, true);
        app.close_inline_editor_and_flush(ui);
        app.html_server.shutdown();
        app.sync_ctrl.request(SyncCommand::Shutdown);
        return true;
    }

    if matches!(action, Action::QuitConfirm) {
        if !ui.has_unsaved_edits() {
            return dispatch(Action::Quit, app, ui);
        }
        if !matches!(ui.overlays.last(), Some(Overlay::Confirm(_))) {
            ui.item_drag.cancel();
            ui.overlays.push(Overlay::confirm(
                "You have unsaved edits. Quit @bitefoundry/notion TUI?",
                Some(Action::Quit),
            ));
        }
        return false;
    }

    if matches!(action, Action::ToggleMouseCapture) {
        let enabled = ui.hover.toggle_capture();
        ui.mouse_capture_sync_needed = true;
        ui.drag_selection.clear();
        ui.item_drag.cancel();
        ui.divider_drag.cancel();
        ui.scrollbar_drag.cancel();
        ui.theme_picker_hover = None;
        ui.info(if enabled {
            "Mouse capture: ON (Alt+M to toggle)"
        } else {
            "Mouse capture: OFF — native select (Alt+M to restore)"
        });
        return false;
    }

    // Mouse clicks, drags, releases, and hover moves
    match action.clone() {
        Action::MouseClick { target, col, row } => {
            return mouse::handle_mouse_click(target, col, row, false, app, ui);
        }
        Action::AltMouseClick { target, col, row } => {
            return mouse::handle_mouse_click(target, col, row, true, app, ui);
        }
        Action::MouseDrag { col, row } => {
            mouse::handle_mouse_drag(col, row, app, ui);
            return false;
        }
        Action::MouseUp { col, row } => {
            return mouse::handle_mouse_up(col, row, app, ui);
        }
        Action::MouseMove { col, row } => {
            mouse::handle_mouse_move(col, row, ui);
            return false;
        }
        Action::CopyDragSelection => {
            if let Some(text) = ui.drag_selection.selected_text() {
                let msg = format!("Copied selection ({} chars)", text.chars().count());
                copy_to_clipboard(&text, &msg, ui);
            }
            return false;
        }
        Action::ClearDragSelection => {
            ui.drag_selection.clear();
            return false;
        }
        _ => {}
    }

    // Route through top overlay first when present — except internal effect actions
    // (e.g., `LoadPreviewImage`, `CycleImageProtocol`, `DownloadMedia`, `OpenUrl`) which must reach the core dispatcher.
    let bypass_overlay = matches!(
        action,
        Action::LoadPreviewImage
            | Action::CycleImageProtocol
            | Action::DownloadMedia(_)
            | Action::OpenHtmlPreview { .. }
            | Action::FetchHtmlPreview { .. }
            | Action::ServeActiveHtml
            | Action::ShowToast(_)
            | Action::OpenUrl(_)
            | Action::OpenMediaUrl { .. }
            | Action::CopyUrlToClipboard(_)
            | Action::OpenOverlay(OverlayKind::ThemePicker)
            | Action::SetTheme(_)
            | Action::PreviewTheme(_)
            | Action::ApplyTheme { .. }
            | Action::RevertTheme(_)
            | Action::TogglePageWidth
            | Action::ToggleShowLinkUrls
            | Action::ToggleInlineImages
            | Action::ToggleNotify
            | Action::CycleSyncInterval
            | Action::SwitchWorkspace(_)
            | Action::AttachFormFile(_)
            | Action::SubmitSlashAppend(_)
            | Action::SubmitPageEdit(_)
            | Action::SubmitCreatePage { .. }
            | Action::ArchiveActivePage
            | Action::ArchivePageById(_)
            | Action::ConfirmArchivePageById { .. }
            | Action::ToggleSidebarFavorite { .. }
            | Action::OpenImagePreviewAt(_)
    );

    if !bypass_overlay {
        if let Some(mut top) = ui.overlays.pop() {
            let was_preview = matches!(top, Overlay::ImagePreview(_) | Overlay::HtmlPreview(_));
            let was_theme_picker = matches!(top, Overlay::ThemePicker(_));
            let outcome = top.handle(&action, app, ui);
            match outcome {
                OverlayOutcome::Handled => {
                    ui.overlays.push(top);
                    return false;
                }
                OverlayOutcome::Close => {
                    if let Overlay::NotionForm(form) = top {
                        if let Some(key) = form.draft_key() {
                            if !(form.title.trim().is_empty() && form.body.trim().is_empty()) {
                                ui.form_drafts.insert(key, (form.title, form.body));
                            }
                        }
                    }
                    ui.active_pixel_graphic = None;
                    if was_preview {
                        ui.bump_preview_request_seq();
                    }
                    if was_theme_picker {
                        ui.theme_picker_hover = None;
                    }
                    return false;
                }
                OverlayOutcome::Dispatch(next) => {
                    ui.overlays.push(top);
                    return dispatch(next, app, ui);
                }
                OverlayOutcome::CloseAndDispatch(next) => {
                    if let Overlay::NotionForm(form) = &top {
                        if let Some(key) = form.draft_key() {
                            ui.form_drafts.remove(&key);
                        }
                    }
                    ui.active_pixel_graphic = None;
                    if was_preview {
                        ui.bump_preview_request_seq();
                    }
                    if was_theme_picker {
                        ui.theme_picker_hover = None;
                    }
                    return dispatch(next, app, ui);
                }
                OverlayOutcome::NotHandled => {
                    ui.overlays.push(top);
                }
            }
        }
    }

    // Route typing, cursor navigation, paste, and undo/redo to the active in-place inline editor
    // (either Notion Native Block-Live editor or full-page Markdown editor) when Canvas is focused
    // and no modal overlay is active.
    if ui.overlays.is_empty() && ui.focus == Focus::Canvas {
        if ui.block_editor.is_some() && editor::handle_block_editor_action(&action, app, ui) {
            return false;
        }
        if ui.inline_editor.is_some() && editor::handle_inline_editor_action(&action, app, ui) {
            return false;
        }
    }

    let action = match navigation::try_dispatch(action, app, ui) {
        Ok(quit) => {
            if !ui.overlays.is_empty() {
                ui.item_drag.cancel();
            }
            return quit;
        }
        Err(action) => action,
    };
    let action = match overlays::try_dispatch(action, app, ui) {
        Ok(quit) => {
            if !ui.overlays.is_empty() {
                ui.item_drag.cancel();
            }
            return quit;
        }
        Err(action) => action,
    };
    let action = match editor::try_dispatch(action, app, ui) {
        Ok(quit) => {
            if !ui.overlays.is_empty() {
                ui.item_drag.cancel();
            }
            return quit;
        }
        Err(action) => action,
    };
    if let Action::MouseScroll { delta, column, row } = action {
        mouse::handle_mouse_scroll(delta, column, row, app, ui);
    }
    if !ui.overlays.is_empty() {
        ui.item_drag.cancel();
    }

    false
}

pub(super) fn open_url_in_browser(url: &str) -> std::io::Result<()> {
    if !bitefoundry_runtime::is_openable_url(url) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Unsupported URL",
        ));
    }
    #[cfg(test)]
    {
        Ok(())
    }
    #[cfg(not(test))]
    {
        open::that(url)
    }
}

pub(super) fn effective_canvas_width(ui: &UiState) -> u16 {
    if ui.zoomed_pane == Some(Focus::Canvas) {
        return ui.term_width;
    }
    if let Some(rect) = ui.hitmap.region_of(HitTarget::Pane(Focus::Canvas)) {
        if ui.comments_drawer_open {
            if let Some(comments_rect) = ui.hitmap.region_of(HitTarget::Pane(Focus::Comments)) {
                return rect
                    .width
                    .saturating_add(comments_rect.width)
                    .saturating_add(1);
            }
        }
        return rect.width;
    }
    if ui.term_width < 80 {
        ui.term_width
    } else if ui.show_sidebar {
        let default_nav_w = if ui.term_width >= 120 { 28 } else { 24 };
        let max_nav_w = ui.term_width.saturating_sub(37).max(16);
        let nav_w = ui
            .sidebar_width_override
            .map(|w| w.clamp(16, max_nav_w))
            .unwrap_or(default_nav_w);
        ui.term_width.saturating_sub(nav_w + 1)
    } else {
        ui.term_width
    }
}

pub(super) fn can_show_comments_drawer(app: &AppState, ui: &UiState) -> bool {
    app.active_view == CanvasView::Page && effective_canvas_width(ui) >= 72
}

pub(super) fn selected_db_row_page(app: &AppState, ui: &UiState) -> Option<NotionPage> {
    match ui.db_view_mode {
        DatabaseViewMode::Board => {
            let cols = app.build_board_columns(ui);
            if cols.is_empty() {
                return None;
            }
            let col_idx = ui.db_board_col.min(cols.len() - 1);
            let col = &cols[col_idx];
            if col.cards.is_empty() {
                return None;
            }
            let row_idx = ui.db_board_row.min(col.cards.len() - 1);
            col.cards.get(row_idx).cloned()
        }
        DatabaseViewMode::Table | DatabaseViewMode::List => {
            let rows = app.filtered_sorted_db_rows(ui);
            if rows.is_empty() {
                return None;
            }
            let row_idx = ui.db_selected_row.min(rows.len() - 1);
            rows.get(row_idx).cloned()
        }
    }
}

pub(super) fn find_media_index_for_block(
    detail: &crate::models::NotionPageDetail,
    block_id: &str,
    url: &str,
) -> Option<usize> {
    detail
        .media
        .iter()
        .position(|m| !block_id.is_empty() && m.block_id == block_id)
        .or_else(|| {
            detail
                .media
                .iter()
                .position(|m| !url.is_empty() && m.url == url)
        })
}

pub(super) fn step_sidebar_selection(
    items: &[crate::ui::app::SidebarItem],
    current: usize,
    delta: i16,
) -> usize {
    if items.is_empty() {
        return 0;
    }
    let max_idx = items.len().saturating_sub(1);
    let mut idx = current.min(max_idx);
    if delta == 0 {
        if !items[idx].is_section_header {
            return idx;
        }
        return ((idx + 1)..items.len())
            .find(|&i| !items[i].is_section_header)
            .or_else(|| (0..idx).rev().find(|&i| !items[i].is_section_header))
            .unwrap_or(0);
    }
    let steps = delta.unsigned_abs() as usize;
    if delta > 0 {
        for _ in 0..steps {
            if let Some(next) = ((idx + 1)..items.len()).find(|&i| !items[i].is_section_header) {
                idx = next;
            } else {
                break;
            }
        }
    } else {
        for _ in 0..steps {
            if let Some(prev) = (0..idx).rev().find(|&i| !items[i].is_section_header) {
                idx = prev;
            } else {
                break;
            }
        }
    }
    if items[idx].is_section_header {
        if let Some(first) = items.iter().position(|it| !it.is_section_header) {
            idx = first;
        }
    }
    idx
}

pub(super) fn copy_to_clipboard(text: &str, ok_msg: &str, ui: &mut UiState) {
    #[cfg(test)]
    {
        ui.pending_osc52 = Some(bitefoundry_tui_mouse::encode_osc52(text));
        ui.success(ok_msg);
    }
    #[cfg(not(test))]
    {
        ui.pending_osc52 = Some(bitefoundry_tui_mouse::encode_osc52_auto(text));
        match arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text.to_string())) {
            Ok(()) => ui.success(ok_msg),
            Err(err) => ui.error(format!("Clipboard error: {err}")),
        }
    }
}
