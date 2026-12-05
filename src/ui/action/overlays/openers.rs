//! Overlay openers, context menu builders, right-click hit resolution, and link extraction.

use crate::ui::{
    app::{AppState, CanvasView, Focus, UiState},
    hitmap::HitTarget,
    overlays::{
        attachments,
        context_menu::{ContextMenu, ContextMenuInput, ContextTarget, SelectedSidebarItem},
        links::LinkExtractorOverlay,
        Overlay, OverlayKind,
    },
};

use super::super::Action;

pub(super) fn try_dispatch(
    action: Action,
    app: &mut AppState,
    ui: &mut UiState,
) -> Result<bool, Action> {
    match action {
        Action::OpenOverlay(kind) => open_overlay(kind, app, ui),
        Action::OpenSearch => {
            ui.overlays.push(Overlay::search());
        }
        Action::OpenFilePicker => {
            ui.overlays.push(Overlay::file_picker());
        }
        Action::OpenContextMenu { col, row } => open_context_menu(col, row, app, ui),
        Action::RightClick { col, row } => handle_right_click(col, row, app, ui),
        Action::OpenLinkExtractor => open_link_extractor(app, ui),
        other => return Err(other),
    }
    Ok(false)
}

fn open_overlay(kind: OverlayKind, app: &mut AppState, ui: &mut UiState) {
    match kind {
        OverlayKind::CommandPalette => ui.overlays.push(Overlay::command_palette()),
        OverlayKind::WorkspaceSwitcher => ui.overlays.push(Overlay::workspace_switcher()),
        OverlayKind::Settings => ui.overlays.push(Overlay::settings()),
        OverlayKind::ThemePicker => {
            if !matches!(ui.overlays.last(), Some(Overlay::ThemePicker(_))) {
                let dirs = bitefoundry_theme::default_theme_dirs(&crate::config::config_dir());
                let dir_refs: Vec<&std::path::Path> =
                    dirs.iter().map(std::path::PathBuf::as_path).collect();
                let catalog = bitefoundry_theme::discover_themes(&dir_refs);
                let current_id = app.config.effective_theme_id();
                ui.theme_before_picker = Some(ui.theme.clone());
                ui.theme_picker_hover = None;
                ui.overlays.push(Overlay::ThemePicker(Box::new(
                    bitefoundry_theme::ThemePickerState::new(catalog, &current_id),
                )));
            }
        }
        OverlayKind::Help => ui.overlays.push(Overlay::help()),
        OverlayKind::Search => ui.overlays.push(Overlay::search()),
        OverlayKind::Attachments => {
            if app.active_view != CanvasView::Page {
                ui.info("Open a Notion page to view media & files");
                return;
            }
            let mut tray = attachments::AttachmentsState::default();
            if let Some(std::borrow::Cow::Owned(draft)) = app.detail_for_block_action(ui) {
                tray.draft_media = Some(draft.media);
            }
            ui.overlays.push(Overlay::Attachments(tray));
        }
        OverlayKind::FilePicker => ui.overlays.push(Overlay::file_picker()),
        OverlayKind::PathInput => ui.overlays.push(Overlay::path_input()),
        _ => {}
    }
}

fn open_context_menu(col: u16, row: u16, app: &mut AppState, ui: &mut UiState) {
    if !ui.overlays.is_empty() {
        return;
    }
    if ui.focus == Focus::Sidebar {
        app.snap_sidebar_selection(ui);
    }
    let target = match ui.focus {
        Focus::Sidebar => ContextTarget::Sidebar,
        Focus::Canvas if app.active_view == CanvasView::Database => ContextTarget::Database,
        Focus::Canvas => ContextTarget::PageCanvas,
        _ => ContextTarget::Global,
    };
    let input = build_context_menu_input(target, app, ui);
    let menu = ContextMenu::build(target, (col, row), &input);
    ui.overlays.push(Overlay::context_menu(menu));
}

fn handle_right_click(col: u16, row: u16, app: &mut AppState, ui: &mut UiState) {
    if ui.item_drag.is_active() {
        ui.item_drag.cancel();
        return;
    }
    ui.item_drag.cancel();
    if !ui.overlays.is_empty() {
        return;
    }
    let hit = ui.hitmap.hit(row, col);
    let target = match hit {
        Some(HitTarget::SidebarRow(idx)) | Some(HitTarget::SidebarToggle(idx)) => {
            ui.focus = Focus::Sidebar;
            ui.sidebar_selected = idx;
            app.snap_sidebar_selection(ui);
            ContextTarget::Sidebar
        }
        Some(HitTarget::Pane(Focus::Sidebar)) | Some(HitTarget::SidebarWorkspaceRoot) => {
            ui.focus = Focus::Sidebar;
            app.snap_sidebar_selection(ui);
            ContextTarget::Sidebar
        }
        Some(HitTarget::CanvasBlock(idx))
        | Some(HitTarget::TodoToggle(idx))
        | Some(HitTarget::ToggleBlock(idx))
        | Some(HitTarget::ChildCard(idx))
        | Some(HitTarget::MediaChip(idx))
        | Some(HitTarget::NotionButton(idx))
        | Some(HitTarget::CodeHtmlPreview(idx)) => {
            ui.focus = Focus::Canvas;
            ui.selected_block = idx;
            app.clamp_canvas_selection(ui);
            if app.active_view == CanvasView::Database {
                ContextTarget::Database
            } else {
                ContextTarget::PageCanvas
            }
        }
        Some(HitTarget::InlineEditorBody) => {
            ui.focus = Focus::Canvas;
            ContextTarget::PageCanvas
        }
        Some(HitTarget::DbRow(idx)) => {
            ui.focus = Focus::Canvas;
            ui.db_selected_row = idx;
            app.clamp_db_selection(ui);
            ContextTarget::Database
        }
        Some(HitTarget::DbBoardCard { col: c, row: r }) => {
            ui.focus = Focus::Canvas;
            ui.db_board_col = c;
            ui.db_board_row = r;
            app.clamp_db_selection(ui);
            ContextTarget::Database
        }
        Some(HitTarget::DbBoardColumn(c)) => {
            ui.focus = Focus::Canvas;
            ui.db_board_col = c;
            app.clamp_db_selection(ui);
            ContextTarget::Database
        }
        Some(HitTarget::Pane(Focus::Canvas)) | Some(HitTarget::DbViewTab(_)) => {
            ui.focus = Focus::Canvas;
            if app.active_view == CanvasView::Database {
                ContextTarget::Database
            } else {
                ContextTarget::PageCanvas
            }
        }
        _ => match ui.focus {
            Focus::Sidebar => {
                app.snap_sidebar_selection(ui);
                ContextTarget::Sidebar
            }
            Focus::Canvas if app.active_view == CanvasView::Database => ContextTarget::Database,
            Focus::Canvas => ContextTarget::PageCanvas,
            _ => ContextTarget::Global,
        },
    };
    let input = build_context_menu_input(target, app, ui);
    let menu = ContextMenu::build(target, (col, row), &input);
    ui.overlays.push(Overlay::context_menu(menu));
}

fn open_link_extractor(app: &mut AppState, ui: &mut UiState) {
    if app.active_view != CanvasView::Page {
        ui.info("Open a Notion page to extract links");
        return;
    }
    if let Some(detail) = app.detail_for_block_action(ui) {
        ui.overlays
            .push(Overlay::links(LinkExtractorOverlay::from_notion_page(
                &detail,
            )));
    } else {
        ui.info("Open a Notion page to extract links");
    }
}

fn build_context_menu_input(
    target: ContextTarget,
    app: &AppState,
    ui: &UiState,
) -> ContextMenuInput {
    match target {
        ContextTarget::Database => ContextMenuInput {
            has_db_rows: !app.filtered_sorted_db_row_refs(ui).is_empty(),
            selected_sidebar_item: None,
        },
        ContextTarget::Sidebar => {
            let sidebar_items = app.build_sidebar_items(ui);
            let selected_sidebar_item = sidebar_items
                .get(ui.sidebar_selected)
                .filter(|it| !it.is_section_header)
                .map(|item| {
                    let url = if item.is_database {
                        app.databases
                            .iter()
                            .find(|d| d.id == item.id)
                            .map(|d| d.url.clone())
                    } else {
                        app.pages
                            .iter()
                            .find(|p| p.id == item.id)
                            .map(|p| p.url.clone())
                    };
                    SelectedSidebarItem {
                        id: item.id.clone(),
                        label: item.label.clone(),
                        is_database: item.is_database,
                        archived: item.archived,
                        url,
                    }
                });
            ContextMenuInput {
                has_db_rows: false,
                selected_sidebar_item,
            }
        }
        ContextTarget::PageCanvas | ContextTarget::Global => ContextMenuInput::default(),
    }
}
