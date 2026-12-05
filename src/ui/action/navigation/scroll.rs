//! Movement, paging, top/bottom jumps, and preview scrolling actions.

use crate::{
    models::DatabaseViewMode,
    ui::{
        app::{AppState, CanvasView, Focus, UiState},
        hitmap::HitTarget,
    },
};

use super::super::{step_sidebar_selection, Action};

pub(super) fn try_dispatch(
    action: Action,
    app: &mut AppState,
    ui: &mut UiState,
) -> Result<bool, Action> {
    match action {
        Action::MoveUp => move_up(app, ui),
        Action::MoveDown => move_down(app, ui),
        Action::PageUp => page_up(app, ui),
        Action::PageDown => page_down(app, ui),
        Action::ScrollTop => scroll_top(app, ui),
        Action::ScrollBottom => scroll_bottom(app, ui),
        Action::PreviewScrollDown => {
            scroll_canvas_preview(app, ui, 3);
        }
        Action::PreviewScrollUp => {
            scroll_canvas_preview(app, ui, -3);
        }
        Action::PreviewScrollHalfPageDown => {
            let half = preview_half_page(ui);
            scroll_canvas_preview(app, ui, i32::from(half));
        }
        Action::PreviewScrollHalfPageUp => {
            let half = preview_half_page(ui);
            scroll_canvas_preview(app, ui, -i32::from(half));
        }
        other => return Err(other),
    }
    Ok(false)
}

fn move_up(app: &mut AppState, ui: &mut UiState) {
    match ui.focus {
        Focus::Sidebar => {
            let items = app.build_sidebar_items(ui);
            ui.sidebar_selected = step_sidebar_selection(&items, ui.sidebar_selected, -1);
            ui.sidebar_follow_selected = true;
        }
        Focus::Canvas => match app.active_view {
            CanvasView::Page => {
                if ui.selected_block > 0 {
                    ui.selected_block -= 1;
                }
                ui.canvas_follow_selected = true;
                ui.canvas_scroll = ui.canvas_scroll.saturating_sub(1);
            }
            CanvasView::Database => match ui.db_view_mode {
                DatabaseViewMode::Board => {
                    app.clamp_db_selection(ui);
                    ui.db_board_row = ui.db_board_row.saturating_sub(1);
                }
                DatabaseViewMode::Table | DatabaseViewMode::List => {
                    app.clamp_db_selection(ui);
                    ui.db_selected_row = ui.db_selected_row.saturating_sub(1);
                }
            },
        },
        Focus::Comments => {
            ui.comments_scroll = ui.comments_scroll.saturating_sub(1);
        }
        Focus::Overlay => {}
    }
}

fn move_down(app: &mut AppState, ui: &mut UiState) {
    match ui.focus {
        Focus::Sidebar => {
            let items = app.build_sidebar_items(ui);
            ui.sidebar_selected = step_sidebar_selection(&items, ui.sidebar_selected, 1);
            ui.sidebar_follow_selected = true;
        }
        Focus::Canvas => match app.active_view {
            CanvasView::Page => {
                let count = app.visible_blocks(ui).len();
                if ui.selected_block + 1 < count {
                    ui.selected_block += 1;
                }
                ui.canvas_scroll = ui.canvas_scroll.saturating_add(1);
                ui.canvas_follow_selected = true;
            }
            CanvasView::Database => match ui.db_view_mode {
                DatabaseViewMode::Board => {
                    let cols = app.build_board_columns(ui);
                    if !cols.is_empty() {
                        ui.db_board_col = ui.db_board_col.min(cols.len() - 1);
                        let cards_len = cols[ui.db_board_col].cards.len();
                        if ui.db_board_row + 1 < cards_len {
                            ui.db_board_row += 1;
                        } else {
                            ui.db_board_row = cards_len.saturating_sub(1);
                        }
                    }
                }
                DatabaseViewMode::Table | DatabaseViewMode::List => {
                    let len = app.filtered_sorted_db_row_refs(ui).len();
                    if ui.db_selected_row + 1 < len {
                        ui.db_selected_row += 1;
                    } else {
                        ui.db_selected_row = len.saturating_sub(1);
                    }
                }
            },
        },
        Focus::Comments => {
            ui.comments_scroll = ui.comments_scroll.saturating_add(1);
        }
        Focus::Overlay => {}
    }
}

fn page_up(app: &mut AppState, ui: &mut UiState) {
    match ui.focus {
        Focus::Sidebar => {
            let items = app.build_sidebar_items(ui);
            ui.sidebar_selected = step_sidebar_selection(&items, ui.sidebar_selected, -10);
            ui.sidebar_follow_selected = true;
        }
        Focus::Comments => {
            ui.comments_scroll = ui.comments_scroll.saturating_sub(10);
        }
        Focus::Canvas | Focus::Overlay => match app.active_view {
            CanvasView::Page => {
                ui.canvas_follow_selected = false;
                ui.canvas_scroll = ui.canvas_scroll.saturating_sub(12);
                ui.selected_block = ui.selected_block.saturating_sub(6);
            }
            CanvasView::Database => match ui.db_view_mode {
                DatabaseViewMode::Table | DatabaseViewMode::List => {
                    app.clamp_db_selection(ui);
                    ui.db_selected_row = ui.db_selected_row.saturating_sub(10);
                }
                DatabaseViewMode::Board => {
                    app.clamp_db_selection(ui);
                    ui.db_board_row = ui.db_board_row.saturating_sub(5);
                }
            },
        },
    }
}

fn page_down(app: &mut AppState, ui: &mut UiState) {
    match ui.focus {
        Focus::Sidebar => {
            let items = app.build_sidebar_items(ui);
            ui.sidebar_selected = step_sidebar_selection(&items, ui.sidebar_selected, 10);
            ui.sidebar_follow_selected = true;
        }
        Focus::Comments => {
            ui.comments_scroll = ui.comments_scroll.saturating_add(10);
        }
        Focus::Canvas | Focus::Overlay => match app.active_view {
            CanvasView::Page => {
                ui.canvas_follow_selected = false;
                ui.canvas_scroll = ui.canvas_scroll.saturating_add(12);
                let max_b = app.visible_blocks(ui).len().saturating_sub(1);
                ui.selected_block = (ui.selected_block + 6).min(max_b);
            }
            CanvasView::Database => match ui.db_view_mode {
                DatabaseViewMode::Table | DatabaseViewMode::List => {
                    let max_r = app.filtered_sorted_db_row_refs(ui).len().saturating_sub(1);
                    ui.db_selected_row = ui.db_selected_row.saturating_add(10).min(max_r);
                }
                DatabaseViewMode::Board => {
                    let cols = app.build_board_columns(ui);
                    if !cols.is_empty() {
                        ui.db_board_col = ui.db_board_col.min(cols.len() - 1);
                        let max_r = cols[ui.db_board_col].cards.len().saturating_sub(1);
                        ui.db_board_row = ui.db_board_row.saturating_add(5).min(max_r);
                    }
                }
            },
        },
    }
}

fn scroll_top(app: &mut AppState, ui: &mut UiState) {
    match ui.focus {
        Focus::Sidebar => {
            let items = app.build_sidebar_items(ui);
            ui.sidebar_selected = step_sidebar_selection(&items, 0, 0);
            ui.sidebar_scroll = 0;
            ui.sidebar_follow_selected = true;
        }
        Focus::Comments => {
            ui.comments_scroll = 0;
        }
        Focus::Canvas | Focus::Overlay => match app.active_view {
            CanvasView::Page => {
                ui.canvas_follow_selected = false;
                ui.canvas_scroll = 0;
                ui.selected_block = 0;
            }
            CanvasView::Database => match ui.db_view_mode {
                DatabaseViewMode::Table | DatabaseViewMode::List => {
                    ui.db_selected_row = 0;
                }
                DatabaseViewMode::Board => {
                    ui.db_board_row = 0;
                }
            },
        },
    }
}

fn scroll_bottom(app: &mut AppState, ui: &mut UiState) {
    match ui.focus {
        Focus::Sidebar => {
            let items = app.build_sidebar_items(ui);
            ui.sidebar_selected = items
                .iter()
                .rposition(|it| !it.is_section_header)
                .unwrap_or(0);
            ui.sidebar_follow_selected = true;
        }
        Focus::Comments => {
            ui.comments_scroll = u16::MAX / 2;
        }
        Focus::Canvas | Focus::Overlay => match app.active_view {
            CanvasView::Page => {
                ui.canvas_follow_selected = false;
                let max_b = app.visible_blocks(ui).len().saturating_sub(1);
                ui.selected_block = max_b;
                ui.canvas_scroll = u16::MAX / 2;
            }
            CanvasView::Database => match ui.db_view_mode {
                DatabaseViewMode::Table | DatabaseViewMode::List => {
                    ui.db_selected_row =
                        app.filtered_sorted_db_row_refs(ui).len().saturating_sub(1);
                }
                DatabaseViewMode::Board => {
                    let cols = app.build_board_columns(ui);
                    if !cols.is_empty() {
                        ui.db_board_col = ui.db_board_col.min(cols.len() - 1);
                        ui.db_board_row = cols[ui.db_board_col].cards.len().saturating_sub(1);
                    }
                }
            },
        },
    }
}

fn preview_half_page(ui: &UiState) -> u16 {
    let height = ui
        .hitmap
        .region_of(HitTarget::Pane(Focus::Canvas))
        .map(|r| r.height)
        .unwrap_or_else(|| ui.term_height.saturating_sub(2));
    (height / 2).max(1)
}

fn scroll_canvas_preview(app: &AppState, ui: &mut UiState, delta: i32) {
    if delta == 0 {
        return;
    }
    let mag = delta.unsigned_abs();
    match app.active_view {
        CanvasView::Page => {
            ui.canvas_follow_selected = false;
            let step = mag.min(u32::from(u16::MAX)) as u16;
            if delta > 0 {
                ui.canvas_scroll = ui.canvas_scroll.saturating_add(step);
            } else {
                ui.canvas_scroll = ui.canvas_scroll.saturating_sub(step);
            }
        }
        CanvasView::Database => {
            let steps = mag as usize;
            match ui.db_view_mode {
                DatabaseViewMode::Table | DatabaseViewMode::List => {
                    let max_r = app.filtered_sorted_db_row_refs(ui).len().saturating_sub(1);
                    if delta > 0 {
                        ui.db_selected_row = ui.db_selected_row.saturating_add(steps).min(max_r);
                    } else {
                        ui.db_selected_row = ui.db_selected_row.saturating_sub(steps);
                    }
                }
                DatabaseViewMode::Board => {
                    let cols = app.build_board_columns(ui);
                    if !cols.is_empty() {
                        ui.db_board_col = ui.db_board_col.min(cols.len() - 1);
                        let max_r = cols[ui.db_board_col].cards.len().saturating_sub(1);
                        if delta > 0 {
                            ui.db_board_row = ui.db_board_row.saturating_add(steps).min(max_r);
                        } else {
                            ui.db_board_row = ui.db_board_row.saturating_sub(steps);
                        }
                    }
                }
            }
        }
    }
}
