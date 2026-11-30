//! Signature Notion-Native Terminal Canvas (`src/ui/notion_view/`):
//! - Minimal 1-line Top Breadcrumb Bar (`Workspace ▾ / Parent / 📄 Page` + `[Width]` `[Sync]` `[? Help]`)
//! - Adaptive Main Canvas:
//!   - Editorial Page Canvas (Centered ~88 col measure vs Full Width, Page Header + Properties Strip,
//!     Interactive Blocks: Callouts, Toggles, To-do Checkboxes, Code Blocks, Unicode Tables,
//!     Inline Images, Child Page/Database Cards, + Comments Peek Drawer `C`)
//!   - Database View (`1 Table`, `2 Board` Kanban, `3 List`, Filter `f`, Sort `s`, New Item `n`).

mod block_editor;
mod blocks;
mod blocks_media;
mod cache;
mod canvas;
mod comments;
mod database;
mod header;
mod inline_editor;
mod print;
mod rich_text;
mod scene;

#[cfg(test)]
mod tests;

use ratatui::{layout::Rect, Frame};

use crate::ui::{
    app::{AppState, CanvasView, UiState},
    hitmap::HitMap,
};

pub(crate) use cache::PageCanvasSceneCache;
pub use header::draw_breadcrumb_bar;
pub(crate) use print::{render_database_rows_print_lines, render_page_print_lines};

pub(super) const EDITORIAL_MAX_COLS: u16 = 88;

/// Main Canvas dispatcher: automatically adapts between Notion Page Canvas and Database View.
pub fn draw(frame: &mut Frame, area: Rect, app: &AppState, ui: &mut UiState, hitmap: &mut HitMap) {
    match app.active_view {
        CanvasView::Page => canvas::draw_page_workspace(frame, area, app, ui, hitmap),
        CanvasView::Database => database::draw_database_view(frame, area, app, ui, hitmap),
    }
}

pub(super) fn short_timestamp(ts: &str) -> String {
    if ts.len() >= 16 {
        ts[..16].replace('T', " ")
    } else {
        ts.to_string()
    }
}
